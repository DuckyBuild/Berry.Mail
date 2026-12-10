# 메일함이 모바일에서 두 칸으로 나뉘어 목록이 좁아짐

- 날짜: 2026-12-09

## 문제
관리자 메일함을 휴대폰(너비 390)으로 열면 폴더 목록과 메일 목록이 좌우 두 칸으로 나뉘었다. 메일 목록 칸이 좁아 주소가 `demo@latchy.a` / `pp`처럼 두 줄로 끊기고 날짜·크기가 세 줄로 쌓였다.

## 원인
`AdminMailbox.svelte`의 compact 미디어 쿼리가 새 메일 작성 중(`.writing`)일 때만 한 칸 배치로 바꾸고, 평소 목록 화면은 넓은 화면용 두 칸 배치(`min(36%, …) 1fr`)를 그대로 썼다. 폴더 목록(`DesignNavList`)에는 좁은 화면용 가로 배치가 없었다.

## 수정
| 파일 | 줄 | 내용 |
|---|---|---|
| `frontend/src/design/DesignNavList.svelte` | 10, 20, 36, 159-182 | `compactRow` 속성 추가. 좁은 화면에서 항목을 가로로 미는 유리 알약 한 줄로 늘어놓음 |
| `frontend/src/mailbox/AdminMailbox.svelte` | 108 | 폴더 목록에 `compactRow` 사용 |
| `frontend/src/mailbox/AdminMailbox.svelte` | 198 | 좁은 화면에서 항상 한 칸 배치, 폴더 줄 아래에 구분선, 도메인 선택 단추가 칸 너비를 넘지 않게 `minmax(0, 1fr)` 지정 |

## 확인
svelte-check 오류 0건, `npm test` 24건 통과. 너비 390(라이트·다크)과 1440에서 메일 10통을 띄운 스크린샷으로 가로 넘침이 없음을 확인. Tailscale 서버에 같은 번들(`index-Dsv7UrtM.js`)이 올라감. 실제 iPhone Safari에서는 미검증.
