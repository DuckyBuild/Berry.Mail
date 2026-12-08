# Python 3.14에서 Pebble 관리 API 테스트 연결 실패

- 날짜: 2026-12-06

## 문제
로컬 Pebble 인증서 발급 후 관리 API에서 테스트 루트 인증서를 읽는 단계가 실패했다.

## 원인
Pebble의 localhost 인증서에 Authority Key Identifier가 없어 엄격한 체인 검증에서 거부됐다.

## 수정
| 파일 | 줄 | 내용 |
|---|---|---|
| `tests/acme_pebble.py` | 108–112 | 부분 체인 검증을 지원하는 환경에서 관리 API에 설정된 인증서를 직접 신뢰하고 호스트 이름을 검증한다. |

## 확인
macOS ARM64 및 Python 3.14에서 HTTP-01·DNS-01 발급, 갱신, 메일 리스너의 인증서 검사 통과.
