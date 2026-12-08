# DNS 레코드 표의 흐린 머리글과 구분선

- 날짜: 2026-12-08

## 문제
도메인 상세와 설정 마법사에서 DNS 표의 머리글 및 행 경계가 흐리게 보임.

## 원인
본문 배경과 가까운 구분선 색을 사용하고, 결과 표의 셀은 바탕색을 상위 카드에 의존함.

## 수정
| 파일 | 줄 | 내용 |
|---|---|---|
| `frontend/src/design/Widgets/DnsResultTable.svelte` | 2–6 | 결과 표에 공통 스타일 적용 |
| `frontend/src/design/dns-table.css` | 1–24 | 불투명한 바탕, 강조 머리글과 행 구분선 적용 |
| `frontend/src/domains/WizardRecords.svelte` | 2–19 | 마법사 표에도 같은 스타일 적용 |

## 확인
디자인 토큰 기준 머리글 글자 대비는 밝은 테마 13.2:1, 어두운 테마 9.3:1.
