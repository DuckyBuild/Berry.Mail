# 직접 발송 경로의 DNS 오류가 원격 SMTP 응답으로 기록됨

- 날짜: 2026-12-04

## 문제
수신 도메인이 메일 수신을 거부하거나 존재하지 않을 때 실패 통지에서 원인을 구별할 수 없었다. 아직 SMTP 서버에 접속하지 않았는데도 대시보드와 통지에 SMTP 응답 코드가 표시됐다.

## 원인
직접 발송 경로가 DNS 조회 실패 및 MX 순환에 SMTP 숫자 코드를 부여했고 저장소가 이를 원격 응답으로 보관했다.

## 수정
| 파일 | 줄 | 내용 |
|---|---|---|
| `crates/core/src/submission.rs` | 54–58, 402–407 | 영구 오류에 원격 응답 유무를 표현하고 상태별 실패 통지 작성 |
| `crates/queue/src/routing.rs` | 86–101, 167–173 | 로컬 라우팅 실패에 원인별 전달 상태 코드 부여 |
| `crates/storage/src/records.rs` | 943–947 | 실제 SMTP 응답이 없는 경우 NULL로 저장 |
| `frontend/src/pages/MailQueue.svelte` | 3–12, 107 | DNS 실패 사유와 전달 상태 코드 표시 |
| `crates/queue/src/routing/tests.rs` | 496 | 로컬 DNS를 통한 세 가지 영구 오류와 일시 오류의 대기열 및 발신자 통지 검증 |

## 확인
격리된 DNS와 SQLite에서 Null MX, NXDOMAIN, MX 순환, SERVFAIL 응답을 검증했다. 영구 오류 통지에는 실제 SMTP 응답이 없는 경우 Diagnostic-Code 필드가 없으며 SERVFAIL은 재시도 대기 상태였다.
