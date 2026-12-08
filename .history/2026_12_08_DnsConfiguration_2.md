# SPF 발송 IP 확인 상태가 도메인 상세에 반영되지 않음

- 날짜: 2026-12-08

## 문제
마법사에서 SPF 발송 IP를 확인한 뒤 상세 화면을 열면 체크가 해제됐다.

## 원인
각 화면에서 별개의 불리언 값을 초기화했다.

## 수정
| 파일 | 줄 | 내용 |
|---|---|---|
| `frontend/src/domains/DnsConfiguration.svelte` | 91 | 공통 저장소의 확인 상태 사용 |
| `frontend/src/domains/DomainWizard.svelte` | 22-26 | 같은 도메인과 발송 주소에 대한 선택 공유 |
| `frontend/src/domains/spfConfirmation.ts` | 9-26 | 확인한 발송 주소 조합을 브라우저에 보관 |

## 확인
프런트엔드 테스트 24건, 타입 검사, 프런트엔드 및 서버 빌드 통과.
