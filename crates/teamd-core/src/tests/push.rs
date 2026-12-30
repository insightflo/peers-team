use super::*;
use crate::db::{
    delete_push_subscription, get_push_prefs, is_in_quiet_hours, list_push_subscriptions,
    neutral_lock_screen_payload, record_push_sent, set_push_prefs, should_send_push_for_task,
    touch_push_subscription_sent, upsert_push_subscription, PushSubscriptionInput,
    NEUTRAL_PUSH_LOCK_SCREEN_BODY,
};

#[test]
fn push_subscription_upsert_list_touch_delete() {
    let conn = setup_empty();
    let input = PushSubscriptionInput {
        endpoint: "https://push.example/sub/1".to_string(),
        p256dh: "key_a".to_string(),
        auth: "auth_a".to_string(),
        person_id: Some("owner".to_string()),
        host_id: Some("mac-1".to_string()),
        user_agent: Some("Safari/18".to_string()),
        enabled: true,
    };

    let created = upsert_push_subscription(&conn, &input).expect("insert push sub");
    assert!(created.sub_id.starts_with("ps_"));
    assert_eq!(created.endpoint, "https://push.example/sub/1");
    assert_eq!(created.p256dh, "key_a");
    assert!(created.enabled);
    assert_eq!(created.last_sent_at, None);

    // Touch last_sent_at and verify upsert preserves sub_id, created_at, and last_sent_at.
    assert!(touch_push_subscription_sent(&conn, &created.sub_id, 1_700_000_000_000).unwrap());

    let updated_input = PushSubscriptionInput {
        p256dh: "key_b".to_string(),
        auth: "auth_b".to_string(),
        user_agent: Some("Safari/18.1".to_string()),
        enabled: false,
        ..input.clone()
    };
    let updated = upsert_push_subscription(&conn, &updated_input).expect("update push sub");
    assert_eq!(updated.sub_id, created.sub_id);
    assert_eq!(updated.created_at, created.created_at);
    assert_eq!(updated.p256dh, "key_b");
    assert_eq!(updated.auth, "auth_b");
    assert!(!updated.enabled);
    assert_eq!(updated.last_sent_at, Some(1_700_000_000_000));

    // Filters
    assert_eq!(
        list_push_subscriptions(&conn, Some("owner"), None, false)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        list_push_subscriptions(&conn, Some("owner"), None, true)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        list_push_subscriptions(&conn, None, Some("mac-2"), false)
            .unwrap()
            .len(),
        0
    );

    // Delete by endpoint and confirm second delete returns false.
    assert!(delete_push_subscription(&conn, "https://push.example/sub/1").unwrap());
    assert!(!delete_push_subscription(&conn, "https://push.example/sub/1").unwrap());
    assert!(list_push_subscriptions(&conn, None, None, false)
        .unwrap()
        .is_empty());

    // Delete by sub_id works too.
    let sub2 = upsert_push_subscription(
        &conn,
        &PushSubscriptionInput {
            endpoint: "https://push.example/sub/2".to_string(),
            enabled: true,
            ..input
        },
    )
    .unwrap();
    assert!(delete_push_subscription(&conn, &sub2.sub_id).unwrap());
}

#[test]
fn push_subscription_validates_required_fields() {
    let conn = setup_empty();
    let err = upsert_push_subscription(
        &conn,
        &PushSubscriptionInput {
            endpoint: "ftp://bad.example/sub".to_string(),
            p256dh: "k".to_string(),
            auth: "a".to_string(),
            person_id: None,
            host_id: None,
            user_agent: None,
            enabled: true,
        },
    )
    .unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));
}

#[test]
fn push_dedup_notifies_same_task_once_per_event_kind() {
    let conn = setup_empty();

    assert!(should_send_push_for_task(&conn, "owner", "t_123", "needs_human", 14).unwrap());
    assert!(record_push_sent(&conn, "owner", "t_123", "needs_human", 1000).unwrap());

    // Duplicate send for same (principal, task, event_kind) is suppressed.
    assert!(!record_push_sent(&conn, "owner", "t_123", "needs_human", 2000).unwrap());
    assert!(!should_send_push_for_task(&conn, "owner", "t_123", "needs_human", 14).unwrap());

    // Different event kind or different principal is still allowed once.
    assert!(should_send_push_for_task(&conn, "owner", "t_123", "blocked", 14).unwrap());
    assert!(should_send_push_for_task(&conn, "person_2", "t_123", "needs_human", 14).unwrap());
}

#[test]
fn push_quiet_hours_wrap_around_and_same_day_windows() {
    // Wrap-around: 22 -> 07
    assert!(is_in_quiet_hours(22, Some(22), Some(7)));
    assert!(is_in_quiet_hours(23, Some(22), Some(7)));
    assert!(is_in_quiet_hours(0, Some(22), Some(7)));
    assert!(is_in_quiet_hours(6, Some(22), Some(7)));
    assert!(!is_in_quiet_hours(7, Some(22), Some(7)));
    assert!(!is_in_quiet_hours(12, Some(22), Some(7)));
    assert!(!is_in_quiet_hours(21, Some(22), Some(7)));

    // Same-day: 13 -> 15
    assert!(is_in_quiet_hours(13, Some(13), Some(15)));
    assert!(is_in_quiet_hours(14, Some(13), Some(15)));
    assert!(!is_in_quiet_hours(12, Some(13), Some(15)));
    assert!(!is_in_quiet_hours(15, Some(13), Some(15)));

    // Equal start/end or unset means no quiet window.
    assert!(!is_in_quiet_hours(3, Some(22), Some(22)));
    assert!(!is_in_quiet_hours(3, None, None));

    // Integration with DB prefs
    let conn = setup_empty();
    let defaults = get_push_prefs(&conn, "owner").unwrap();
    assert!(defaults.enabled);
    assert_eq!(defaults.quiet_start_hour, None);

    set_push_prefs(&conn, "owner", true, Some(22), Some(7)).unwrap();
    assert!(!should_send_push_for_task(&conn, "owner", "t_q", "urgent", 23).unwrap());
    assert!(!should_send_push_for_task(&conn, "owner", "t_q", "urgent", 6).unwrap());
    assert!(should_send_push_for_task(&conn, "owner", "t_q", "urgent", 7).unwrap());

    // Disabling prefs suppresses push even outside quiet hours.
    set_push_prefs(&conn, "owner", false, Some(22), Some(7)).unwrap();
    assert!(!should_send_push_for_task(&conn, "owner", "t_q", "urgent", 12).unwrap());

    // Reject half-configured quiet window.
    let err = set_push_prefs(&conn, "owner", true, Some(22), None).unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));
}

#[test]
fn push_neutral_lock_screen_payload_hides_task_details() {
    let payload = neutral_lock_screen_payload();
    assert_eq!(payload.body, "확인할 일이 생겼어요");
    assert_eq!(payload.body, NEUTRAL_PUSH_LOCK_SCREEN_BODY);
    assert_eq!(payload.url, "/");
}
