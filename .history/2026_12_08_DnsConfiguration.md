# DNS 설정 저장 결과 표시

- 날짜: 2026-12-08

## 문제
레코드 생성 버튼을 눌러도 저장 여부를 알아보기 어려웠다.

## 원인
마법사는 저장 완료를 표시하지 않았고 상세 화면의 안내는 섹션 맨 아래에 있었다.

## 수정
| 파일 | 줄 | 내용 |
|---|---|---|
| `frontend/src/domains/DnsConfiguration.svelte` | 280–289 | 저장 버튼 근처에 완료 안내 표시 |
| `frontend/src/domains/DomainWizard.svelte` | 98–100 | 현재 입력에 해당하는 저장 성공 및 오류 표시 |
| `frontend/tests/setup.browser.mjs` | 383 | 저장 완료 안내 검사 |

## 확인
별도 서버에서 공인 IP를 비우고 저장하여 MX 및 TXT 생성과 완료 안내를 확인했다.
