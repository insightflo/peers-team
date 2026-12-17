    use super::*;

    #[test]
    fn validate_mcp_url_and_host_id_reject_injection() {
        assert_eq!(
            validate_mcp_teamd_url("https://team.example.com/").unwrap(),
            "https://team.example.com"
        );
        assert_eq!(
            validate_mcp_teamd_url("http://127.0.0.1:8787").unwrap(),
            "http://127.0.0.1:8787"
        );
        assert!(validate_mcp_teamd_url("javascript:alert(1)").is_err());
        assert!(validate_mcp_teamd_url("http://evil.com/$(whoami)").is_err());
        assert!(validate_mcp_teamd_url("http://evil.com/'$(id)'").is_err());
        assert!(validate_mcp_teamd_url("http://evil.com/\"foo").is_err());
        assert!(validate_mcp_teamd_url("http://user:pass@evil.com").is_err());

        assert!(derive_mcp_host_id(Some("win-claude_01"), None).is_ok());
        assert!(derive_mcp_host_id(Some("../evil"), None).is_err());
        assert!(derive_mcp_host_id(Some("bad'quote"), None).is_err());
        let auto = derive_mcp_host_id(None, Some("Win Claude #1")).unwrap();
        assert!(auto.starts_with("mcp-win-claude-1-"));
    }

    #[test]
    fn snippets_are_well_formed_json_and_toml() {
        let snips = build_mcp_snippets("http://127.0.0.1:8787/mcp", "pt_test_token_123");
        let gen: Value = serde_json::from_str(snips["generic_json"].as_str().unwrap()).unwrap();
        assert_eq!(
            gen["mcpServers"]["peers-team"]["url"],
            "http://127.0.0.1:8787/mcp"
        );
        assert_eq!(
            gen["mcpServers"]["peers-team"]["headers"]["Authorization"],
            "Bearer pt_test_token_123"
        );
        assert!(snips["claude_code"]
            .as_str()
            .unwrap()
            .contains("claude mcp add --transport http peers-team"));
        assert!(snips["codex_toml"]
            .as_str()
            .unwrap()
            .contains("[mcp_servers.peers-team]"));
        assert!(snips["curl_probe"]
            .as_str()
            .unwrap()
            .contains("\"method\":\"initialize\""));
    }

    #[test]
    fn compact_tools_flag_reads_query_and_header() {
        let make_req = |query: Vec<(&str, &str)>, headers: Vec<(&str, &str)>| HttpRequest {
            method: "POST".to_string(),
            path: "/mcp".to_string(),
            query: query
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
                .collect(),
            body: Vec::new(),
        };

        assert!(!compact_tools_enabled(&make_req(vec![], vec![])));
        assert!(!compact_tools_enabled(&make_req(
            vec![("compact_tools", "0")],
            vec![]
        )));
        assert!(compact_tools_enabled(&make_req(
            vec![("compact_tools", "1")],
            vec![]
        )));
        assert!(compact_tools_enabled(&make_req(
            vec![("compact_tools", "true")],
            vec![]
        )));
        assert!(compact_tools_enabled(&make_req(
            vec![],
            vec![("X-MCP-Compact-Tools", "1")]
        )));
        assert!(compact_tools_enabled(&make_req(
            vec![],
            vec![("X-MCP-Compact-Tools", "TRUE")]
        )));
    }

    #[test]
    fn meta_tool_definitions_and_search_work_cleanly() {
        let meta = meta_tool_definitions();
        let meta_arr = meta.as_array().unwrap();
        assert_eq!(meta_arr.len(), 2);
        let names: Vec<&str> = meta_arr
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, vec!["team_search_tools", "team_call_tool"]);

        let all = search_mcp_tools("", true);
        assert_eq!(all["total_tools"], MCP_TOOL_NAMES.len());
        assert_eq!(all["matched_count"], MCP_TOOL_NAMES.len());
        assert!(all["tools"][0].get("inputSchema").is_some());

        let filtered = search_mcp_tools("evidence stage", false);
        assert!(filtered["matched_count"].as_u64().unwrap() >= 1);
        let first = &filtered["tools"][0];
        assert_eq!(first["name"], "submit_evidence");
        assert!(first.get("inputSchema").is_none());

        let none = search_mcp_tools("zzz_nonexistent_tool_xyz", true);
        assert_eq!(none["matched_count"], 0);
    }
