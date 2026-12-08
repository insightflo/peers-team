# `peers-relay`: Blind E2EE 중계 아키텍처 설계서

> **문서 버전**: `v1.1` (Doriterm `docs/transport.md` v1.13 와이어 계약 반영) · **대상 시스템**: `peers-team` (`teamd` / `peers-reporter` / `web/team.html`) & `peers-bridge`
> **구현 현황**: Track B 자체 호스팅 단일 Rust 바이너리(`crates/peers-relay`)는 **Doriterm v1.13 와이어 계약 기준 구현 완료** · Track A(Cloudflare Workers DO), 호스트/클라이언트 Noise E2EE 어댑터 및 VAPID 푸시는 Phase 2~3 로드맵.
> **목적**: 인바운드 포트·SSH 역터널·VPN 없이 macOS·Linux·Windows 및 모바일 브라우저를 종단간 암호화(E2EE)로 연결하는 선택적 무지식(Blind) WSS 중계 전송 계층 명세

> **3줄 요약**
> 1. 호스트와 클라이언트 모두 **아웃바운드 WSS(`443/8443/2053`)**만 개시해 macOS ALF 차단, NAT/CGNAT, `ssh -R` 좀비 터널, 모바일 VPN 설치 장벽을 제거한다.
> 2. **Track A(Cloudflare Workers + SQLite Durable Objects)**와 **Track B(자체 호스팅 단일 Rust 바이너리 `peers-relay`)**가 100% 동일한 와이어 프로토콜을 공유한다.
> 3. 릴레이는 암호문을 복호화할 수 없는 순수 바이트 다중화 포워더로 동작하며, `Noise_IK`/`IKpsk2` + `CPace-Ristretto255` + `CREDIT`/`BATCH` + `Session Resume` + `Wake-watch` + Zero-Knowledge Push로 실전 안정성을 보장한다.

---

## 1. 배경 및 목표

### 1.1 기존 네트워크 구조의 운영 병목

현재 `peers-team`의 `teamd`·`peers-reporter` 및 `peers-bridge` 허브는 **Tailscale 메쉬 VPN** 또는 **`ssh -R` 리버스 터널**을 전제로 원격 통신을 구성한다. 3-OS(macOS · Linux · Windows) 멀티 에이전트 환경과 이동 중 모바일 콘솔 사용이 늘어나면서 네 가지 구조적 한계가 반복된다.

| 운영 병목 | 발생 원인 | 현장 영향 |
|---|---|---|
| **macOS ALF 인바운드 차단** | macOS Application Layer Firewall(ALF)은 Apple 공증(notarization)이 없는 로컬 빌드 Rust 바이너리(`teamd`, 로컬 허브)의 인바운드 TCP `accept()`를 차단하거나 반복 허용 팝업을 띄운다. | 무인 운영 맥 호스트에서 바이너리를 재빌드할 때마다 원격 접속이 끊긴다. |
| **NAT / CGNAT / 기업 방화벽** | 가정용 이중 NAT, 모바일 LTE/5G CGNAT, 사내·공용 Wi-Fi 프록시는 인바운드 포트 포워딩 및 UDP 홀펀칭(DERP 우회 포함)을 제한한다. | 원격 워커의 증거 전송 지연, 콘솔 SSE 단절. |
| **`ssh -R` 리버스 터널 취약성** | 노트북 절전·네트워크 전환 시 반개방(half-open) 좀비 소켓이 남아 원격 포트를 점유하며, 호스트별 SSH 키·`autossh`·`GatewayPorts` 관리가 누적된다. | 터널은 살아 있는 것처럼 보이지만 실제 요청이 타임아웃되는 침묵 장애 발생. |
| **모바일·외부 브라우저 접속 장벽** | 이동 중 스마트폰에서 `web/team.html` 대표 결정 대기함(ADR 승인)이나 `peers-bridge`에 접속하려면 단말마다 VPN 앱 설치·로그인을 선행해야 한다. | 긴급 승인(`Need you`) 및 리스크 대응 지연. |

### 1.2 설계 목표: 아웃바운드 전용 Blind WSS 릴레이

- **인바운드 포트 `0개`**: 호스트(`teamd` / `peers-bridge`)와 클라이언트(`peers-reporter` / 브라우저 / 모바일 PWA) 모두 오직 아웃바운드 TLS/WSS 연결만 생성한다. macOS ALF, Windows Defender 인바운드 규칙, 공유기 포트 포워딩이 전혀 필요 없다.
- **Zero-VPN / Zero-SSH**: 별도 데몬 VPN이나 SSH 터널 프로세스 없이 표준 HTTPS 포트(`443`, 대체 `8443`/`2053`)만으로 3-OS 및 모바일 브라우저를 연결한다.
- **완전 무지식(Zero-Knowledge / Blind) 경계**: 릴레이는 라우팅과 흐름 제어에 필요한 최소 메타데이터만 관찰하며, 증거 번들·소스코드 diff·터미널 I/O·인증 토큰·페어링 비밀은 암호학적으로 열람·변조 불가능하다.
- **선택적(Opt-in) 전송 계층**: 기존 LAN/Tailscale 직접 연결을 대체 강제하지 않는다. `--relay-url`이 설정된 호스트·클라이언트에서만 활성화되며, 상위 응용 프로토콜(HTTP/1.1 REST, SSE `/api/team/stream`, `/evidence`, `/heartbeat`, `peers-bridge` WS)은 수정 없이 E2EE 가상 스트림 위로 통과한다.

### 1.3 `peers-bridge` vs `peers-team` 역할 분리 및 공용 전송 계층

`peers-relay`는 상위 두 시스템의 도메인 책임을 침범하지 않는 순수 바이트스트림 전송 어댑터다.

| 계층 | 시스템 | 핵심 책임 | `peers-relay` 활용 방식 |
|---|---|---|---|
| **커뮤니케이션 계층** | **`peers-bridge`** | 에이전트·인간 실시간 메신저, 채널/멘션 라우팅, 음성(Voice) 스트림, 모바일 푸시 발송 | 원격 에이전트 세션, 모바일 메신저 PWA, 저지연 터미널/음성 스트림을 E2EE 터널로 중계 |
| **PM · 신뢰 레일 계층** | **`peers-team`** (`teamd` + `peers-reporter`) | 멀티 레포 WBS·간트, 6단계 암호화 증거 검증(`POST /evidence`), `scope_globs` 영역 격리, PR 배포 레일(`Inflight`), ADR 결정 대기함(`web/team.html`) | 3-OS `peers-reporter` 증거·하트비트 업링크, 외부 모바일 브라우저의 `web/team.html` + SSE 직결, `Need you` 무지식 푸시 |
| **선택적 전송 계층** | **`peers-relay`** (본 설계) | 아웃바운드 WSS 다중화, `Noise` E2EE 세션 확립, 페어링 슬롯 중계, 백프레셔·재개·푸시 패스스루 | 두 시스템이 동일 프로토콜과 `crates/peers-relay` 라이브러리를 공유(별도 `hostId` 또는 단일 호스트 내 서비스 멀티플렉싱) |

```mermaid
flowchart TB
    subgraph Clients["클라이언트 (아웃바운드 WSS 전용)"]
        B["브라우저 / 모바일 PWA - web/team.html · peers-bridge UI"]
        R["peers-reporter 데몬 - macOS · Linux · Windows"]
    end

    subgraph Relay["peers-relay (선택적 Blind E2EE 전송 계층)"]
        TA["Track A: Cloudflare Workers - Room DO + PairSlot DO"]
        TB["Track B: 자체 Rust 바이너리 - Oracle A1 / VPS (443/8443/2053)"]
    end

    subgraph Hosts["호스트 (아웃바운드 WSS 업링크 · 인바운드 포트 0)"]
        TD["peers-team (teamd) - PM · 증거 검증 · PR 레일 · SSE"]
        PB["peers-bridge 허브 - 메신저 · 음성 · 푸시 트리거"]
    end

    B -- "WSS + Noise E2EE (0x01..0x04)" --> TA
    B -- "WSS + Noise E2EE (0x01..0x04)" --> TB
    R -- "WSS + Noise_IK (0x01)" --> TA
    R -- "WSS + Noise_IK (0x01)" --> TB

    TD -- "GET /v1/host/hostId (Ed25519 + 5B Mux)" --> TA
    TD -- "GET /v1/host/hostId (Ed25519 + 5B Mux)" --> TB
    PB -- "GET /v1/host/hostId (Ed25519 + 5B Mux)" --> TA
    PB -- "GET /v1/host/hostId (Ed25519 + 5B Mux)" --> TB
```

---

## 2. 인프라 2-트랙 설계 (Cloudflare Workers DO vs 자체 Rust 바이너리)

`peers-relay`는 운영 환경(무관리 글로벌 엣지 vs 자체 통제·무제한 대역폭)에 따라 두 가지 배포 트랙을 제공한다. **두 트랙은 §3 와이어 프로토콜과 HTTP 경로를 100% 동일하게 구현**하므로, 호스트와 클라이언트는 설정에서 엔드포인트 URL만 교체하거나 Primary/Fallback으로 병행 운용할 수 있다.

### 2.1 Track A: Cloudflare Workers + SQLite Durable Objects

서버 운영 부담 없이 전 세계 엣지 PoP에서 저지연·초저비용으로 운용하는 서버리스 트랙이다.

```
┌────────────────────────────────────────────────────────────────────────────┐
│ Cloudflare Edge Worker (Stateless Router: /v1/host/*, /v1/client/*, /pair) │
└───────────────┬─────────────────────────────────────────┬──────────────────┘
                │ idFromName(hostId)                      │ idFromName(slot3)
                ▼                                         ▼
┌───────────────────────────────────────┐  ┌─────────────────────────────────┐
│ Room DO (호스트 hostId당 정확히 1개)   │  │ PairSlot DO (3-char Crockford)  │
│ - Blast-Radius 완전 격리              │  │ - Base32 32^3 = 32,768 슬롯     │
│ - Host Uplink WS (1)                  │  │ - 저장: {hostId, noisePub, sign} │
│ - Pending(<=8, 10s) / Active(<=32) WS │  │ - 비밀/키 미보관 (TTL 600s)      │
│ - WebSocket Hibernation API           │  │ - 10/slot · 3/IP (10m) 레이트리밋 │
│ - AutoResponse("ping" -> "pong")      │  └─────────────────────────────────┘
│ - 90s Alarm Reaper                    │
│ - SQLite: 공개키 핀닝·푸시 메타 최소저장│
└───────────────────────────────────────┘
```

#### 핵심 컴포넌트 및 과금·격리 메커니즘

1. **`Room` DO (`hostId`당 1 인스턴스 — Blast-Radius Isolation)**
   - 라우팅 키: `env.ROOM.idFromName(hostId)`.
   - 특정 호스트에 연결 폭주, 악성 스캐너, 대용량 스트림 백프레셔가 발생하더라도 해당 `Room` DO 내부의 메모리·레이트리밋·큐에만 국한되며 다른 호스트(`hostId`)의 가용성과 지연시간에 영향을 주지 않는다.
   - 단일 스레드 이벤트 루프 모델이므로 호스트 업링크 승격(`takeover`), `Pending → Active` 전이, `CREDIT` 회계, 공정 축출이 락 경합 없이 원자적으로 실행된다.
   - SQLite 백엔드 스토리지에는 최소 영구 메타데이터(호스트 Ed25519 공개키 확인 캐시, 단기 통계)만 보관하며, `DATA` 암호문 페이로드는 디스크에 절대 기록하지 않는다.

2. **`PairSlot` DO (3-char Crockford Base32 단기 슬롯)**
   - 라우팅 키: `env.PAIR_SLOT.idFromName(slotCode3)`.
   - 모호 문자(`I, L, O, U`)를 제외한 **Crockford Base32 3자리**(`0-9, A-H, J-K, M-N, P-T, V-Z`, 총 `32³ = 32,768` 슬롯)를 **600초(10분) TTL**로 임대한다.
   - 8자리 페어링 코드(`XXX-XXXXX`)의 앞 3자리(`XXX`)만으로 클라이언트가 `GET /v1/pair/<slot>`에서 대상 `hostId`·`noiseStaticPub`·`signPub`(및 선택 v1.9 `expiresAt`·`slotSig`)을 해석할 수 있으며, 뒤 5자리 비밀은 릴레이에 전송되지 않는다. 슬롯당 `10회/10분`, IP당 `3회/10분` 예산을 강제한다.

3. **`WebSocket Hibernation API` + `setWebSocketAutoResponse("ping" → "pong")`**
   - 모든 호스트·클라이언트 소켓을 `ctx.acceptWebSocket(ws, tags)`로 수락하고, 세션 메타데이터(`sid`, `role`, `state`, `class`, `ipHash`, `credit`)를 `ws.serializeAttachment()`에 직렬화한다.
   - 트래픽이 없는 유휴 상태에서는 DO 인스턴스가 메모리에서 해제(Hibernate)되어도 엣지 PoP가 TCP/TLS/WebSocket 연결을 유지한다.
   - 생성자에서 `ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"))`을 등록해, 클라이언트·호스트의 주기적 텍스트 `"ping"` 프레임에 **DO를 깨우지(wake) 않고** 엣지 런타임이 `"pong"`을 즉시 회신한다.
   - 결과적으로 24시간 상시 대기 호스트도 활성 CPU 실행 시간이 거의 `0ms`에 수렴해 **유휴 비용 거의 $0**을 달성한다.

4. **90초 Alarm Reaper (`alarm()`)**
   - 연결이 1개 이상 존재할 때 90초 주기 DO Alarm을 유지한다.
   - 매 주기마다 ① 10초를 초과한 미승인 `Pending` 소켓 정리(`4408`) ② 마지막 수신 시각이 90초 유예 임계치를 넘긴 반개방 소켓 강제 `close(4408)` ③ 만료된 `PairSlot` 레코드 및 레이트리밋 버킷 정리를 수행한다.
   - 활성 소켓이 `0개`가 되면 다음 Alarm을 예약하지 않아 완전 휴면(Zero-Wake) 상태로 진입한다.

### 2.2 Track B: 자체 호스팅 단일 바이너리 Rust `peers-relay` (Oracle A1 / VPS — 구현 완료)

외부 클라우드 벤더 종속을 피하거나 대용량 로그·음성·CI 아티팩트 트래픽을 고정 비용(Oracle Cloud Free Tier A1 ARM64 또는 소형 VPS)으로 무제한 처리하기 위한 자체 호스팅 트랙이다. 현재 `crates/peers-relay` 단일 정적 바이너리(`tokio` + `tokio-tungstenite` + `ring`, 외부 HTTP 프레임워크 의존성 0개)로 구현되어 있으며 `scripts/run-relay.sh`로 즉시 기동할 수 있다.

```
┌─────────────────────────────────────────────────────────────────────────┐
│ peers-relay (단일 정적 Rust 바이너리 · Tokio + tokio-tungstenite + ring) │
├─────────────────────────────────────────────────────────────────────────┤
│ HTTP/WS Listener (직접 바인딩 또는 리버스 프록시/TLS 종단 :443/:8443/:2053)│
├────────────────────────────────────┬────────────────────────────────────┤
│ RelayInner.rooms: HashMap<HostId>  │ RelayInner.pair_slots: HashMap     │
│ - uplink: Option<HostUplink>       │ - host_id, noise_static_pub,       │
│ - sessions: Pending(<=8, 10s)      │   sign_pub, Option<PairSlotSig>    │
│           / Active(<=32)           │ - expires_at: Instant (TTL 600s)   │
│ - fair-IP eviction & 4MiB ack cap  │ - bounded RateLimiter (10/slot,3/IP│
├────────────────────────────────────┴────────────────────────────────────┤
│ Background Tasks: Reaper Task (Pending 10s / Idle 90s) · /healthz       │
└─────────────────────────────────────────────────────────────────────────┘
```

- **보안 기본값 (`--public-origin` / `--trust-proxy-headers`)**:
  - 기본값(`--trust-proxy-headers` 미지정)에서는 클라이언트가 보낸 `Host`, `X-Forwarded-Proto`, `CF-Connecting-IP`, `X-Forwarded-For` 헤더를 **신뢰하지 않는다**(Cross-Origin Ed25519 서명 리플렉션 및 IP 스푸핑 원천 차단).
  - 비루프백 주소(`0.0.0.0` 등)에 바인딩할 때는 `--public-origin wss://relay.example.com`(또는 신뢰 리버스 프록시 뒤 `--trust-proxy-headers`) 지정을 강제한다.
- **멀티 포트 리스닝(`443` / `8443` / `2053`) + 클라이언트 Multi-Port Race (Phase 2 배포 구성)**:
  - 앞단 리버스 프록시(Caddy/Nginx/Cloudflare Tunnel) 또는 향후 내장 `rustls` 리스너로 `443`·`8443`·`2053`을 동시 노출하고, 호스트/클라이언트는 Happy-Eyeballs 방식의 **Staggered Multi-Port Race**(`0ms → 443`, `250ms → 8443`, `500ms → 2053`)로 방화벽·프록시 차단을 우회한다.

### 2.3 Track A vs Track B 비교 매트릭스

| 항목 | Track A (Cloudflare Workers + SQLite DO · Phase 2) | Track B (자체 호스팅 Rust `peers-relay` · 구현 완료) |
|---|---|---|
| **런타임 스택** | TypeScript Workers + SQLite Durable Objects | 단일 정적 Rust 바이너리 (`tokio` + `tokio-tungstenite` + `ring`) |
| **격리 단위** | `hostId`당 독립 `Room` DO 프로세스/격리 | `hostId`별 `Room` 상태 + 세션별 4 MiB 버퍼/슬롯·버킷 상한 |
| **글로벌 지연시간** | 전 세계 300+ 엣지 PoP 자동 근접 라우팅 | VPS 리전 기준 단일/다중 리전(DNS GeoIP 구성 시 확장) |
| **유휴 비용** | Hibernation + `AutoResponse("ping"→"pong")`로 **거의 $0** | Oracle A1 Free Tier **$0/월** 또는 소형 VPS 고정 월정액 |
| **대량 트래픽 과금** | Workers 요청·WS 메시지 수 기반 종량(`BATCH` 병합으로 5~20배 절감) | 대역폭 한도 내 추가 메시지 과금 없음(대용량 로그·음성에 유리) |
| **방화벽 우회** | Cloudflare 엣지 표준 443/8443/2053 자동 지원 | 리버스 프록시/TLS 멀티포트(`443/8443/2053`) + Multi-Port Race |
| **권장 운용 전략** | 즉각 시작·외부 모바일 저지연 Primary 또는 Track B 장애 시 Fallback | 주권형(Self-Hosted) 상시 메인 릴레이 + 대용량 증거/음성 처리 |

---

## 3. 와이어 프로토콜 & 종단간 암호화 (Zero-Knowledge 경계)

### 3.1 호스트 식별자(`hostId`) 및 업링크 인증 (`GET /v1/host/<hostId>`)

#### `hostId` 결정적 도출
호스트는 최초 초기화 시 2개의 독립 키쌍을 생성해 로컬 권한 `0600` 파일에 저장한다:
- **업링크 서명 키쌍**: `Ed25519` (`H_sig_sk`, `H_sig_pk` 32B) — 릴레이에 호스트 소유권 증명 전용.
- **종단간 암호화 정적 키쌍**: `X25519` (`H_dh_sk`, `H_dh_pk` 32B) — 클라이언트 `Noise_IK`/`IKpsk2` 전용.

`hostId`는 `H_sig_pk`로부터 암호학적으로 도출된다(타인의 `hostId` 선점 원천 차단, Doriterm `docs/transport.md` v1.13 호환):

```
hostId = RFC4648Base32LowerNoPad( SHA-256(H_sig_pk)[0..16] )   # 128-bit -> 26 chars (a-z, 2-7)
```

> **키 분리 원칙**: 서명용 `Ed25519` 키(`signPub`)와 DH용 `X25519` 키(`noiseStaticPub`)를 분리하고, 페어링 슬롯 등록 시 두 공개키를 클라이언트에 바인딩해 교차 프로토콜 키 혼용 공격을 차단한다.

#### 오리진 결속 챌린지-응답 핸드셰이크 (Origin-Bound Anti-Replay, Doriterm v1.13)

1. 호스트가 `GET /v1/host/<hostId>[?credit=1&batch=1&pass=1]`로 WSS 업그레이드를 요청한다.
2. 릴레이는 32바이트 CSPRNG `challenge`를 원시 바이너리 프레임(정확히 32B)으로 송신한다(10초 내 응답 필수, 초과 시 `4408`).
3. 호스트는 다음 입력 바이트열에 대해 `Ed25519` 서명(64B)을 계산한다:
   ```
   sig_input = "doriface-relay-v1" || relayOrigin || hostId || challenge
   ```
   - `"doriface-relay-v1"`: 17바이트 고정 ASCII 도메인 분리자(Doriterm v1.13 호환).
   - `relayOrigin`: 정규화된 WebSocket 오리진 문자열(예: `wss://relay.example.com`, 트레일링 슬래시 제거). **서명에 `relayOrigin`을 결속**함으로써 릴레이 A에서 획득한 서명을 릴레이 B로 재전송하는 Cross-Origin Reflection/MitM 공격을 원천 차단한다.
   - `hostId`: 26바이트 소문자 RFC 4648 Base32 `hostId`.
   - `challenge`: 32바이트 원시 난수.
4. 호스트가 `[signPub (32B) || signature (64B)]` (총 96B)를 회신한다.
5. 릴레이 검증:
   - `host_id_of(signPub) == hostId` 일치 확인(불일치 또는 길이 오류 시 `4403 Unauthorized`).
   - `Ed25519::verify(signPub, sig_input, signature)` 검증(실패 시 `4403 Unauthorized`).
   - 검증 성공 시 기존 업링크가 존재하면 새 업링크로 원자적 교체(`takeover`)하고 구 업링크를 `4409 Replaced`로 종료한다. 별도 OK 프레임 없이 즉시 다중화 모드로 전환되며(`?pass=1` 협상 시 호스트가 빈 `PASS(7)` 프레임으로 릴레이 시계를 요청할 수 있음), 텍스트 `"ping"` → `"pong"`으로 연결 활성을 확인할 수 있다.

```mermaid
sequenceDiagram
    participant H as Host (teamd / peers-bridge)
    participant R as peers-relay (Blind · v1.13)
    participant C as Client (Browser / peers-reporter)

    Note over H,R: 1) Host Uplink Origin-Bound Auth
    H->>R: WSS GET /v1/host/<hostId>?credit=1&batch=1&pass=1
    R-->>H: challenge (raw 32B CSPRNG)
    H->>R: signPub (32B) || Ed25519_Sign("doriface-relay-v1" || relayOrigin || hostId || challenge)
    R->>R: Verify host_id_of(signPub) == hostId & Sig (fail -> 4403, replace -> 4409)
    R-->>H: Ready (host may query PASS clock if ?pass=1)

    Note over C,R: 2) Client Connect -> Pending(8, 10s)
    C->>R: WSS GET /v1/client/<hostId>[?credit=1&pair=<slot>]
    R->>H: [type=1 OPEN][sid][0B or 3B slot]

    Note over C,H: 3) E2EE Handshake (First-Byte kind 0x01..0x04)
    C->>R: [kind || Noise/CPace/Resume Msg1] (Opaque)
    R->>H: [type=2 DATA][sid][Opaque Msg1]
    H->>H: Dispatch by kind -> Noise Verify
    H->>R: [type=2 DATA][sid][Opaque Msg2]
    R->>R: First host DATA promotes sid: Pending(8) -> Active(32)
    R->>C: [Opaque Msg2]

    Note over C,H: 4) Multiplexed E2EE Stream + Flow Control
    C->>R: [Noise AEAD Ciphertext] / text "a:<total>"
    R->>H: [type=2 DATA][sid] / [type=6 CREDIT][sid][delta u32 LE]
    H->>R: [type=8 BATCH][ [DATA sid ...] [CREDIT sid ...] ]
    R->>C: [Noise AEAD Ciphertext] / text "c:<bytes>"
```

### 3.2 5바이트 바이너리 다중화 프레임 (Host Uplink Wire Format · v1.13)

호스트 ↔ 릴레이 단일 WSS 연결 위의 모든 바이너리 메시지는 **5바이트 고정 헤더**로 시작한다(`crates/peers-relay/src/wire.rs` 기준).

```
 0                   1                   2                   3                   4
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|   type (u8)   |                  sessionId (u32 Little-Endian)                |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                             payload (0 .. N bytes)                            |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- `sessionId = 0`: 호스트 ↔ 릴레이 제어 평면 전용(`PAIR_SLOT`, `PAIR_SLOT_ACK`, `PASS`, `BATCH`).
- `sessionId >= 1`: 릴레이가 단조 증가(랩어라운드 시 활성 충돌 회피)로 발급하는 클라이언트 세션 식별자.
- **프레임 크기 제한**: 단일 WebSocket 바이너리 메시지 상한 **`1 MiB` (`1,048,576 B`)** (`DATA` 페이로드 최대 `1,048,571 B`, 초과 시 `1009 Message Too Big`). 프로토콜 위반 시 `4402`, 미인증 `4403`, 호스트 오프라인 `4404`, 타임아웃·4MiB 백프레셔 초과 `4408`, 업링크 교체 `4409`, 잘못된 페어링 슬롯 `4410`, 예산·활성 상한 초과 `4429`.

| `type` (u8) | 이름 | 방향 | `sessionId` | `payload` 바이너리 명세 및 의미 (v1.13 구현 계약) |
|---:|---|---|---|---|
| `1` | `OPEN` | Relay → Host | 신규 `sid` | `0B` (일반 접속) 또는 `3B ASCII` (유효 `?pair=<slot>` 접속 시 대문자 3자리 슬롯) — 새 클라이언트 WS가 `Pending` 풀에 진입했음을 통지. |
| `2` | `DATA` | 양방향 | 활성/대기 `sid` | `[opaque_bytes 0..1048571B]` — 클라이언트↔호스트 간 종단간 암호화 페이로드. 릴레이는 바이트를 해석·변경하지 않으며, 호스트가 해당 `sid`로 **첫 `DATA`를 보낼 때 `Pending → Active`로 승격**한다. |
| `3` | `CLOSE` | 양방향 | 대상 `sid` | `[code u16 LE]` (정확히 2B) — 세션 종료 통지. 양측 소켓·버퍼·크레딧 즉시 회수. |
| `4` | `PAIR_SLOT` | Host → Relay | `0` | `0B` (현재 슬롯 해제), `35B` (`slot(3B) \|\| noiseStaticPub(32B)`), 또는 `107B` v1.9 서명 등록(`slot(3B) \|\| noiseStaticPub(32B) \|\| expiresAt(u64 BE) \|\| slotSig(64B)`). 3자리 Crockford Base32 슬롯 600초 TTL 등록. |
| `5` | `PAIR_SLOT_ACK` | Relay → Host | `0` | `[status u8 (0=registered/cleared, 1=taken, 2=malformed)][slot 3B ASCII]` — 슬롯 등록·해제 결과 회신. |
| `6` | `CREDIT` | 양방향 (`?credit=1`) | 대상 `sid` | `[delta_bytes u32 LE]` (정확히 4B) — 수신 측이 소비한 바이트 반환(`64 KiB` 단위 병합 및 전량 drain 시 플러시). 클라이언트 텍스트 프레임 `a:<total>` ↔ `c:<bytes>`와 연동. |
| `7` | `PASS` | 양방향 (`?pass=1`) | `0` | Host → Relay: `0B` 빈 요청 / Relay → Host: `[relay_now_ms u64 BE]` (8B) — 호스트가 릴레이 현재 UNIX 밀리초 시계를 조회(v1.13 시계 전용). |
| `8` | `BATCH` | 양방향 (`?batch=1`) | `0` | 반복 레코드 `[frame_len u32 LE][5B inner header + inner payload]...` — 다수의 내부 프레임을 단일 WS 메시지로 병합. **원자적 선검증 후 실행**(하나라도 잘못되거나 중첩 `BATCH`면 전체 미실행 및 `4402` 종료). |

### 3.3 클라이언트 첫 바이트 `kind` 디스패치 & 종단간 암호화

클라이언트는 `GET /v1/client/<hostId>`로 WSS 연결을 맺은 뒤 첫 번째 바이너리 메시지의 **첫 바이트(`kind`)**로 진입 프로토콜을 선언한다. 릴레이는 이 메시지를 그대로 `[type=2 DATA][sid][...]`로 호스트에 포워딩하고, **호스트의 암호 엔진**이 `kind`를 분기 처리한다.

| `kind` (1B) | 경로 | 암호 스택 | 상세 흐름 및 보안 속성 |
|---:|---|---|---|
| `0x01` | **Paired Connect** (기등록 장치/브라우저) | `Noise_IK_25519_ChaChaPoly_BLAKE2s` | 호스트의 정적 `X25519` 공개키(`H_dh_pk`)와 자신의 키쌍(`C_dh_sk/pk`)을 이미 보유한 `peers-reporter` 및 페어링 완료 브라우저용. 페이로드: `[0x01][e(32B) \|\| enc(s)(48B) \|\| enc(app_hello)]`. **1-RTT 상호 인증 + 전방 비밀성 + 신원 은닉**(클라이언트 공개키가 암호화되어 릴레이에 노출되지 않음). |
| `0x02` | **8-Char Pairing Code** (수동 코드 입력) | `CPace-Ristretto255` + `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` | 호스트 터미널/UI가 표시한 8자리 Crockford Base32 코드 `XXX-XXXXX`(예: `7K9-M4Q2R`) 입력. ① 앞 3자리(`7K9`)로 `GET /v1/pair/7K9` 조회해 `hostId` 획득 ② 뒤 5자리(25-bit 비밀)로 **Balanced PAKE(`CPace-Ristretto255`)** 1-RTT 교환 수행(도메인 분리자 `"peers-cpace-v1" \|\| hostId \|\| slot3`) ③ 도출된 32B `isk`를 `psk`로 주입해 `Noise_IKpsk2` 실행. **오프라인 사전 공격 불가**, 3회 실패 시 호스트가 `PAIR_SLOT(revoke)`로 슬롯 즉시 소각. |
| `0x03` | **QR / Magic Link (`#fragment`)** | URL `#fragment` 32B Secret + `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` | 모바일 QR 또는 매직 링크: `https://console.example.com/#v1.<hostId>.<b64u(H_dh_pk)>.<b64u(psk_32B)>`. HTTP 규격상 `#fragment`는 브라우저가 서버·프록시·릴레이·로그에 **절대 전송하지 않는다**. 클라이언트가 256-bit `psk_32B`를 `Noise_IKpsk2`에 직접 넣어 1-RTT로 상호 인증 후 장기 `C_dh_pk`를 호스트에 등록한다(1회성 `psk` 즉시 폐기). |
| `0x04` | **Session Resume** (무손실 재개) | `1 MiB Sent Ring` + `HMAC-BLAKE2s` | Wi-Fi↔LTE 전환 등 단절 직후 재연결. 페이로드: `[0x04][resume_token 16B][last_rx_seq u64 LE][mac 32B]`, 여기서 `mac = HMAC-BLAKE2s(resume_key, "peers-resume-v1" \|\| hostId \|\| resume_token \|\| last_rx_seq)`. 검증 통과 시 Noise 재협상 없이 기존 대칭 키·시퀀스를 이어받아 누락 바이트만 재전송(§4.3). |

#### E2EE 터널 내부 가상 스트림 계층 (호스트 ↔ 클라이언트 평문 전용)
Noise 핸드셰이크 완료 후 AEAD 복호화된 평문 내부에서는 `teamd` HTTP/SSE와 `peers-bridge` WS를 경량 내부 서브프레임으로 실어 나른다:

```
Inner Plaintext Frame (AEAD 내부 — 릴레이 완전 불가시):
[channel u8 (1=HTTP_REQ, 2=HTTP_RES, 3=SSE_EVENT, 4=BRIDGE_WS, 5=PTY_IO)]
[req_id u32 LE][seq u64 LE][flags u8 (FIN/ERR)][body bytes...]
```

### 3.4 위협 모델 & Zero-Knowledge 경계 매트릭스

릴레이 서버가 퍼블릭 클라우드(Track A)이거나 제3자 VPS(Track B)이고, 심지어 **릴레이 운영자 또는 침해자가 모든 메모리·네트워크 패킷을 실시간 덤프**한다고 가정(Honest-but-Curious + Active MitM)했을 때의 정확한 보안 경계다.

| 자산 / 정보 항목 | 릴레이 가시성 | 릴레이 변조 가능성 | 암호학적 근거 및 완화책 |
|---|:---:|:---:|---|
| `hostId` (26자 해시) | **보임** | 불가 (공개키 해시 검증) | `SHA-256(signPub)[0..16]` RFC 4648 Base32 파생. 호스트 실제 이름·조직명 미포함. |
| 호스트 / 클라이언트 송신원 IP | **보임** | 해당 없음 | 네트워크 계층 필수값. 기본값에서 프록시 IP 헤더를 신뢰하지 않으며, 공정 축출·레이트리밋 메모리 용도 외 미저장. |
| 패킷 타이밍 · 크기 · 연결 시각 | **보임** | 지연/드롭만 가능 | 트래픽 분석 완화 필요 시 `256B` 버킷 선택적 패딩 적용 가능. |
| `OPEN`/`CLOSE`/`CREDIT`/`PASS` | **보임** | 위조해도 무효 | 악성 릴레이가 가짜 세션을 밀어 넣어도 호스트의 `Noise` 핸드셰이크를 통과 불가. |
| `PairSlot` 3자리 코드 (`XXX`) | **보임 (600s)** | 도용 불가 | 라우팅 조회용 포인터일 뿐이며 뒤 5자리 CPace 비밀은 릴레이에 평문 노출되지 않음. |
| **`peers-team` 증거 번들 / 코드 diff / ADR / WBS** | **절대 불가** | **절대 불가** (AEAD 감지) | `ChaCha20-Poly1305` 종단간 암호화 + 64-bit 단조 nonce. 1비트 변조 시 즉시 세션 파기. |
| **`peers-bridge` 메시지 / 터미널 I/O / 음성** | **절대 불가** | **절대 불가** (AEAD 감지) | 동일 Noise E2EE 전송 키. 전방 비밀성(ephemeral X25519)으로 장기 키 유출 시에도 과거 세션 복호화 불가. |
| **`DEVICE_TOKEN`, GitHub PAT, 콘솔 쿠키/비밀번호** | **절대 불가** | **절대 불가** | E2EE 내부 HTTP/SSE 계층에서만 전송. 릴레이는 HTTP 헤더 자체를 볼 수 없음. |
| **QR / 매직 링크 `#fragment` 32B 비밀** | **절대 불가** | **절대 불가** | RFC 3986 fragment는 브라우저 로컬 전용(HTTP/WS 미전송). `Noise_IKpsk2` PSK로만 소비. |
| **모바일 푸시 알림 제목·본문** | **절대 불가** | **절대 불가** | 호스트가 기기 공개키(`p256dh`)로 RFC 8291 `aes128gcm` 암호화 완료 후 릴레이에 전달(§4.5). |

---

## 4. 실전 안정성 메커니즘 5종

로컬 LAN과 달리 공용 인터넷·모바일 셀룰러·노트북 절전 환경에서는 **연결 폭주, HOL 블로킹, 네트워크 핸드오프, 절전 좀비 소켓, 백그라운드 절전 푸시** 5가지가 실전 가용성을 좌우한다.

### 4.1 2단계 입장 제어 (`Pending(8, 10s)` → `Active(32)`) & 공정 축출

```mermaid
stateDiagram-v2
    [*] --> Pending: "Client WSS Connect (상한 8)"
    Pending --> Active: "Host 첫 DATA(type=2) 수신 (상한 32)"
    Pending --> Closed: "10s 인증 타임아웃 (4408) / Fairest-IP 축출 (4408)"
    Active --> Closed: "정상 종료 / 4MiB 백프레셔 초과 (4408) / 상한 초과 (4429)"
    Closed --> [*]
```

1. **2-Pool 입장 정책 (v1.13 구현)**:
   - **`Pending` 풀 (최대 `8`슬롯, 수명 `10초`)**: 인증 전 신규 클라이언트가 머무는 격리 구역. 10초 내에 호스트로부터 첫 `DATA(type=2)`가 도착하지 않으면 릴레이가 `CLOSE(4408)`로 즉시 차단한다.
   - **`Active` 풀 (최대 `32`슬롯)**: 호스트가 암호 검증 후 첫 `DATA`를 회신한 세션만 승격한다(초과 시 `4429 Rate Limited`).
2. **Fairest-IP 축출 (단일 IP 독점 방지)**:
   - `Pending(8)`이 포화된 상태에서 새 진입이 발생하면, **동일 소스 IP 중 가장 많은 대기 세션을 점유한 IP 그룹**에서 **가장 오래 대기(oldest connected)** 상태인 세션을 축출(`4408`)한다.
   - 단일 장애 노드나 악성 봇이 8개 슬롯을 점거해도 다른 정상 IP의 접속을 막지 못한다.
3. **Human Browser 우선순위 확장 (`human` > `machine`, Phase 2 계획)**:
   - 현재 v1.13 릴레이는 클라이언트 종류에 무관하게 순수 블라인드 공정 축출을 적용한다. Phase 2에서 호스트 어댑터가 `peers-reporter` 백그라운드 세션과 브라우저 세션을 구분할 때, `peers-reporter`는 이미 로컬 원자적 `FileOutbox`(`write → fsync → rename`)와 지수 백오프(`2s → 60s`)를 보유하므로 일시 재연결 시에도 증거·하트비트 유실이 `0건`이다.

### 4.2 세션별 `CREDIT` 흐름 제어 + `BATCH` 병합

단일 업링크 WSS 위에 대용량 트래픽(예: 빌드 로그·증거 업로드 `sid=1`)과 저지연 트래픽(예: 대표의 ADR 승인 클릭·SSE `sid=2`)이 공존할 때, 느린 세션 하나가 전체 업링크 TCP 송신 버퍼를 막는 **Head-of-Line(HOL) Blocking**을 방지한다.

| 파라미터 | 기본값 | 역할 및 동작 |
|---|---:|---|
| **초기/최대 In-Flight 윈도우** | **`512 KiB`** | 세션당 송신 측이 확인(`CREDIT`) 없이 보낼 수 있는 최대 미확인 바이트. 초과 시 해당 `sid`만 일시 정지하고 다른 `sid`는 정상 통과. |
| **`CREDIT` 보충 단위 (Step)** | **`64 KiB`** | 수신 측이 애플리케이션 버퍼로 `64 KiB` 이상 drain할 때마다 `CREDIT(type=6, delta)`를 1회 반환(초소형 제어 패킷 남발 방지). |
| **세션별 하드 버퍼 상한** | **`4 MiB`** | 릴레이 미확인(`a:<n>`) 누적 바이트가 단일 `sid` 또는 업링크에서 `4 MiB`를 초과하면 해당 소켓을 `4408`로 격리 종료. |
| **`BATCH` Coalescing 창** | **`3ms` 또는 `64 KiB`** | 이벤트 루프 1 tick / 최대 `3ms` 동안 발생한 다수의 소형 프레임(`DATA`, `CREDIT`, `OPEN`, `CLOSE`)을 단일 `BATCH(type=8)` WS 메시지로 병합 송신. |

- **비용 및 성능 효과**:
  - Cloudflare Workers(Track A)에서 초당 수십 건의 소형 SSE/터미널/크레딧 프레임을 `BATCH`로 묶어 **WebSocket 메시지 과금 단위를 5~20배 절감**한다.
  - 송신 스케줄러는 `human` 세션 및 소형 프레임(`<= 4 KiB`)에 우선 라운드로빈 가중치를 두어, 백그라운드 업로드 중에도 콘솔 클릭 응답성을 `<20ms` 수준으로 유지한다.

### 4.3 `Session Resume` (1 MiB Sent Ring · 무손실 Wi-Fi↔LTE 핸드오프)

```
Host Sent Ring Buffer (세션당 1 MiB 순환 버퍼, Grace Window 60s)
┌────────────────────────────────────────────────────────────────────┐
│ ... [seq 4100] [seq 4101] [seq 4102] ... [seq 4118] [seq 4119]     │
└───────────────────▲──────────────────────────────────────▲─────────┘
                    │                                      │
          last_rx_seq = 4101 (Client 보고)         latest_seq = 4119
                    └─────── 누락 구간 4102..4119 즉시 재전송 ───────┘
```

1. 활성 Noise 세션마다 호스트는 전송 완료한 암호 프레임과 64-bit 단조 시퀀스(`seq`)를 **1 MiB 순환 링 버퍼(Sent Ring)**에 보관한다.
2. 클라이언트 소켓 단절(`CLOSE` 또는 네트워크 단절)이 발생해도 호스트는 세션을 즉시 폐기하지 않고 **`60초` Grace Window** 동안 대칭 키 상태와 1 MiB 링 버퍼를 유지한다.
3. 모바일 기기가 Wi-Fi → LTE/5G로 전환된 뒤 새 WSS 연결을 열고 첫 바이트 `0x04` (`[0x04][resume_token 16B][last_rx_seq u64 LE][HMAC-BLAKE2s 32B]`)를 송신한다.
4. 호스트가 HMAC 검증에 성공하면:
   - **Hit (`last_rx_seq`가 1 MiB 링 내 존재)**: 누락된 `last_rx_seq + 1 .. latest_seq` 프레임을 즉시 재전송하고 새 1회성 `resume_token`을 발급한다. 브라우저는 페이지 리로드나 SSE 끊김 없이 이어서 동작한다.
   - **Miss (1 MiB 초과 유실 또는 60초 만료)**: `RESUME_EXPIRED` 응답 후 클라이언트가 자동으로 `0x01(Noise_IK)` 새 세션을 수립하고 `Last-Event-ID` 기반 상태 스냅샷을 재동기화한다.

### 4.4 `Wake-watch` (노트북 절전 복귀 즉각 감지 및 재연결)

macOS/Windows 노트북이 잠자기(Sleep)에서 깨어나면 OS TCP 스택이 반개방(half-open) 소켓을 즉시 정리하지 않아 30초~수 분간 업링크가 먹통이 되는 현상을 제거한다.

```
매 2초 tick 루프 (호스트 업링크 & peers-reporter 내장):
  prev_wall = SystemTime::now(), prev_mono = Instant::now()
  loop every 2s:
    wall_dt = now_wall - prev_wall
    mono_dt = now_mono - prev_mono
    if wall_dt > 10s || mono_dt > 10s || |wall_dt - mono_dt| > 10s:
        // System Sleep -> Wake 점프 감지!
        1. 기존 반개방 WSS 소켓 즉시 강제 종료 (TCP FIN 대기 안 함)
        2. 재연결 지수 백오프 타이머 0ms로 리셋
        3. Multi-Port Race(443/8443/2053)로 즉시 재접속 & Ed25519 Takeover
```

- **왜 Wall-clock과 Monotonic을 함께 보는가**: OS 커널별로 절전 중 `Instant`(예: macOS `CLOCK_UPTIME_RAW`, Linux `CLOCK_MONOTONIC`)는 멈추고 `SystemTime`만 점프하는 반면, 일부 환경/VM에서는 스케줄러 지연으로 `mono_dt` 자체가 `>10s`로 튄다. 두 시계의 절대 경과와 상호 괴리(`|wall_dt - mono_dt| > 10s`)를 모두 감시함으로써 **3-OS 전역에서 절전 복귀를 2초 이내 100% 감지**하고 `<1초` 내에 새 업링크를 회복한다.

### 4.5 Zero-Knowledge Mobile Push (`aes128gcm` VAPID 패스스루)

모바일 PWA가 화면 꺼짐·백그라운드 상태일 때도 `peers-team`의 대표 결정 대기함(`Need you`, `one-way` 리스크 스레드, `attempt >= 3 blocked`)과 `peers-bridge` 긴급 멘션을 평문 노출 없이 전달한다.

```mermaid
sequenceDiagram
    participant SW as Mobile PWA (Service Worker)
    participant H as Host (teamd / peers-bridge)
    participant R as peers-relay (VAPID Proxy)
    participant P as APNs / FCM

    Note over SW,H: 초기 1회: E2EE 세션 내부에서 푸시 구독 등록
    SW->>H: Noise E2EE -> {endpoint, p256dh, auth}

    Note over H,P: 이벤트 발생 (예: ADR 승인 요청 / one-way 리스크)
    H->>H: 알림 JSON을 기기 p256dh/auth로 RFC 8291 aes128gcm 암호화
    H->>R: POST /v1/push (Ed25519 서명) {endpoint, ttl, urgency, aes128gcm_ciphertext}
    R->>R: VAPID(ES256 JWT) 헤더만 부착 (본문 복호화 불가)
    R->>P: HTTP POST endpoint (Content-Encoding: aes128gcm)
    P->>SW: Encrypted Push Delivery
    SW->>SW: 기기 개인키로 복호화 -> 로컬 알림 표시
```

- **보안 및 책임 분리**:
  - **호스트**: 푸시 알림 평문 생성과 RFC 8291(`aes128gcm`) 암호화를 전담한다.
  - **릴레이**: VAPID 서명 키 관리와 APNs/FCM 송신만 대행하는 **패스스루 프록시**다. 릴레이와 Apple/Google 모두 알림 제목·과제명·대화 내용을 볼 수 없다.
  - **최소 노출 페이로드**: 알림 본문에는 요약 신호(예: `[peers-team] 승인 대기 1건`)만 담고, 상세 ADR/증거 원문은 사용자가 알림을 탭해 `0x04 Session Resume` 또는 `0x01 Noise_IK`로 콘솔을 열었을 때 E2EE 터널로 로드한다.

---

## 5. 단계적 도입 로드맵 (Phase 1 ~ 3) & 크레이트 경계

### 5.1 Rust 워크스페이스 통합 및 `crates/peers-relay` 경계

기존 `peers-team` 워크스페이스(`crates/teamd-core`, `crates/teamd`, `crates/peers-reporter`)의 경량 코어를 깨뜨리지 않도록, 릴레이 프로토콜·암호·클라이언트·자체 서버를 단일 신규 크레이트 **`crates/peers-relay`**에 캡슐화하고 Cargo feature flag로 역할을 분리한다.

```
peers_team/
├── Cargo.toml                  # workspace.members에 "crates/peers-relay" 포함 (구현 완료)
├── scripts/
│   └── run-relay.sh            # Track B 자체 릴레이 실행 스크립트 (구현 완료)
├── crates/
│   ├── teamd-core/             # [무변경] SQLite WAL, 상태 머신, 6단계 증거 검증
│   ├── teamd/                  # [Phase 2] --relay-url 옵션 시 호스트 업링크 어댑터 기동
│   ├── peers-reporter/         # [구현 완료] WakeWatch 절전 감지 + [Phase 2] --relay-url 어댑터
│   └── peers-relay/            # [구현 완료] Doriterm v1.13 호환 Blind E2EE 릴레이 서버
│       ├── Cargo.toml          # tokio + tokio-tungstenite + ring + serde_json
│       └── src/
│           ├── lib.rs          # 크레이트 공개 API re-export (구현 완료)
│           ├── wire.rs         # hostId, Ed25519 오리진 인증, 5B Mux(1..8), PAIR_SLOT/CREDIT/BATCH 코덱 (구현 완료)
│           ├── relay.rs        # HTTP(/healthz, /v1/pair) + WS 룸/페어링/레이트리밋/공정축출/백프레셔/리퍼 (구현 완료)
│           ├── main.rs         # 단일 바이너리 CLI (--host, --port, --public-origin, --trust-proxy-headers) (구현 완료)
│           ├── crypto.rs       # [Phase 2] Noise_IK/IKpsk2(snow), CPace-Ristretto255, Session Resume
│           ├── host.rs         # [Phase 2] Host Uplink 클라이언트 (teamd / peers-bridge 임베드)
│           ├── client.rs       # [Phase 2] Machine Client 커넥터 (peers-reporter 임베드)
│           └── push.rs         # [Phase 3] RFC 8291 aes128gcm 암호화 + VAPID 패스스루
└── workers/
    └── peers-relay-cf/         # [Phase 2] Track A Cloudflare Workers + Room DO + PairSlot DO
```

#### 기존 `teamd` · `peers-reporter`와의 무침습 통합 방식
- `teamd`는 현재 순수 stdlib TCP HTTP/1.1 + SSE 서버(`127.0.0.1:8787`)를 유지한다. `--relay-url`이 지정되면 `peers-relay::host` 어댑터가 백그라운드 스레드에서 아웃바운드 WSS 업링크를 유지하며, E2EE 터널로 들어온 내부 HTTP/SSE 스트림을 로컬 루프백 `127.0.0.1:<port>`로 투명 브리지한다.
- `peers-reporter`는 `--relay-url` 및 `--host-id`가 주어지면 로컬 단기 프록시 소켓 또는 `peers-relay::client` 전송기로 기존 `POST /evidence`, `POST /heartbeat` 요청을 전달한다. 기존 `FileOutbox`와 지수 백오프 코드는 1줄도 변경하지 않는다.

### 5.2 단계별 구현 로드맵 및 공수 추정

| 단계 | 목표 및 핵심 산출물 | 대상 크레이트 / 모듈 | 예상 공수 | 완료 기준 (Definition of Done) |
|---|---|---|---:|---|
| **Phase 1**<br/>코어 프로토콜 ·<br/>Track B 서버 ·<br/>3-OS 머신 터널 | • **구현 완료**: `crates/peers-relay` (`wire.rs`·`relay.rs`·`main.rs` — Ed25519 오리진 결속, 5B Mux, `PAIR_SLOT`, `CREDIT`/`BATCH`, `Pending(8,10s)→Active(32)`, 공정 축출, 90s 리퍼, `scripts/run-relay.sh`) 및 `peers-reporter` `WakeWatch`<br/>• **잔여(Phase 1b)**: `Noise_IK` 어댑터(`crypto.rs`), `teamd` `--relay-url` 업링크, `peers-reporter` `0x01 Noise_IK` 어댑터 및 멀티포트 레이스(`443/8443/2053`) | `crates/peers-relay`<br/>`crates/teamd`<br/>`crates/peers-reporter` | **2~3주**<br/>(10~14 인일) | • macOS ALF 활성 + 인바운드 포트 `0개` 환경에서 3-OS(`macOS`·`Linux`·`Windows`) `peers-reporter`가 Track B 경유로 `POST /evidence`·`/heartbeat` 통과<br/>• 노트북 절전 복귀 후 `<2초` 내 업링크 자동 재수립<br/>• 패킷 캡처 검증: 평문 토큰·증거 노출 `0B` |
| **Phase 2**<br/>브라우저 E2EE ·<br/>Track A Workers DO ·<br/>`Session Resume` | • `workers/peers-relay-cf`: `Room` DO + `PairSlot` DO + Hibernation API + `setWebSocketAutoResponse("ping"→"pong")` + 90s Alarm<br/>• `0x02` 8자리 코드(`CPace-Ristretto255` + `Noise_IKpsk2`) & `0x03` `#fragment` QR/매직링크<br/>• `0x04 Session Resume` (`1 MiB Sent Ring` + `HMAC-BLAKE2s`)<br/>• `web/team.html`용 경량 WASM E2EE 브리지 및 `⑥ 팀원·장치` 페어링 QR/코드 UI | `workers/peers-relay-cf`<br/>`crates/peers-relay/crypto.rs`<br/>`crates/teamd/src/installer.rs`<br/>`web/team.html` (어댑터) | **2~3주**<br/>(10~15 인일) | • VPN 없는 스마트폰 LTE 브라우저에서 QR 스캔 1회로 `web/team.html` 접속 및 ADR 승인 완료<br/>• Wi-Fi↔LTE 강제 전환 시 SSE 이벤트 무손실 복구(`Session Resume` Hit)<br/>• Track A ↔ Track B 동일 프로토콜 적합성 테스트(Conformance Suite) 100% 통과 |
| **Phase 3**<br/>`peers-bridge` 통합 ·<br/>ZK Mobile Push ·<br/>프로덕션 하드닝 | • `peers-bridge` 허브에 `peers-relay::host` 결합(메신저·음성·터미널 I/O 블라인드 중계)<br/>• Zero-Knowledge Mobile Push (`push.rs`: RFC 8291 `aes128gcm` + VAPID 패스스루) 연동 — `Need you` 인박스·`one-way` 경보·긴급 멘션 푸시<br/>• `cargo-fuzz` 파서 퍼징, `32+8` 포화·축출 부하 테스트, 72시간 소크(Soak) 테스트, 익명 `/metrics` | `crates/peers-relay/push.rs`<br/>`peers-bridge` 어댑터<br/>`tests/` 부하·퍼징 스위트 | **1.5~2주**<br/>(7~10 인일) | • 화면 꺼진 모바일 PWA에서 `Need you` / 멘션 푸시 수신 및 탭 직결 복귀<br/>• 72시간 소크 테스트 메모리 증가 0%, 유휴 Track A 월 추정 비용 `<$0.50`<br/>• 릴레이 메모리/로그 감사 시 PII·평문 `0건` 확인 |

**총 예상 공수**: 약 **5.5 ~ 8주 (27 ~ 39 인일)** — Phase 1 종료 시점부터 즉시 `ssh -R`·macOS ALF 문제를 해소하고 3-OS 실환경 운용에 투입할 수 있다.

### 5.3 구현 착수 전 확정할 아키텍처 결정 사항 (ADR 체크리스트)

1. **브라우저 암호 엔진 패키징**: `web/team.html`의 단일 파일·무빌드 배포 원칙을 유지하기 위해 `Noise_IK`/`IKpsk2` + `CPace-Ristretto255` 브라우저 모듈을 인라인 base64 WASM(`~45 KiB gzip`)으로 내장할지, 별도 `/assets/relay-crypto.wasm`으로 제공할지 결정.
2. **`peers-team`과 `peers-bridge`의 `hostId` 매핑**: 동일 머신에서 실행 시 단일 `hostId` 업링크 위에 내부 `channel` 멀티플렉싱으로 공유할지(모바일 QR 1회 페어링 장점), 독립 `hostId` 2개로 분리할지(장애·권한 완전 격리 장점) 결정.
3. **브라우저 HTTP/SSE 터널링 진입 방식**: Service Worker의 `fetch` 가로채기(기존 `web/team.html` REST/SSE 코드 무수정)와 명시적 `RelayTransport` 래퍼(iOS Safari PWA 수명 주기 안정성 우위) 중 기본 경로 선택.
4. **Track A / Track B 페일오버 정책**: 호스트가 Primary 1곳에만 연결하고 장애 시 Secondary로 전환할지(단순·저비용), 듀얼 액티브 업링크를 유지할지 결정(초기에는 **Primary + 자동 Failover** 권장).
