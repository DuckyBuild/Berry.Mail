# DNS 마법사에 이전 불일치 결과와 SPF 미검증 표시

- 날짜: 2026-12-08

## 문제
이미 게시된 레코드가 마법사에서 불일치 또는 미검증으로 보였다.

## 원인
기존 도메인의 일반 레코드는 마지막 저장 결과를 표시했다. SPF 제안은 일반 레코드 검증 배열에 없고, 게시된 정책은 표에서 제외했다.

## 수정
| 파일 | 줄 | 내용 |
|---|---|---|
| `frontend/src/domains/DomainWizard.svelte` | 65-72 | 기존 설정을 열 때 레코드와 정책 재조회 |
| `frontend/src/domains/setupGuide.ts` | 113-124 | 게시된 정책과 누락된 정책 제안 구분 |
| `frontend/src/domains/WizardRecords.svelte` | 26 | 정책 조회 결과로 TXT 행 상태 표시 |

## 확인
프런트엔드 검사와 테스트 23건 통과.
