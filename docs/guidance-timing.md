# 안내 시점

## 속도 읽기 (GTA 6)

- 게임의 `GET_ENTITY_SPEED` 값은 오래된 값이 남을 수 있다. 실제 기록에서 차가 3.5 m/s 로 가속하는 동안 게임이
  알려 준 속도는 1.61 m/s 에 머물렀고, 그래서 회전 안내가 늦었다.
- 그래서 게임 속도 값은 차 위치가 같은 값으로 읽힌 시간 + 0.4 초보다 오래되지 않았을 때만 믿고, 아니면 위치
  변화로 계산한 속도를 쓴다. 게임 값은 최대 2 초까지만 쓴다(`3ce3167`). 수정 후 같은 상황의 두 회전 안내는
  5.65 초, 8.08 초 전에 나왔다.

## 일시정지

- 게임을 일시정지하면 재생을 멈추고, 재개하면 멈춘 곳부터 이어서 재생한다(`3ce3167`).
- Mandy 실제 게임에서 오디오 출력 측정기로 확인했다: 일시정지 동안 출력 0, 재개 직후 남은 안내가 이어서 나왔다
  (`6c4ee4f`).

## 다른 안내 뒤에서 기다리는 회전 안내

- 회전 직전 안내가 출발 인사 같은 안내 뒤에서 기다릴 때, 회전 1 초 전(`AT_TURN_MARGIN_S`)까지 끝날 수 있는
  동안만 기다린다. 이 판단은 매 순간 현재 속도로 다시 한다. 기다리는 동안 차가 빨라지는 경우를 놓치지 않기
  위해서다(`dafd890`).
- 회전 안내는 교차로 안으로 들어가 버릴 때만 버린다.
- 실제 기록(c3-speed-pause-k4)에서 회전 안내가 45 m(3.1 초) 전에야 나오던 것이 인사를 끊고 111.7 m 전에
  나오게 됐다. Mandy 실제 게임(c3-loud-n1)에서 회전 4 곳의 마지막 안내는 7.5~9.0 초 전에 나왔다(`ef1aba0`).

## 경로 재탐색 안내

- 계산 중에는 재탐색 안내를 만들지 않는다. 새 경로가 실제로 준비된 뒤에만 판정한다. GTA 6의 `calc=1`은 점이
  두 개 이상이면 이미 사용할 수 있는 경로이고, `calc=2`만 계산 중이다(GTA IV는 별도의 계산 상태가 없다).
- 차가 옛 경로에서 7 m보다 멀리 떨어졌을 때, 새 경로가 **운전자가 해야 할 일**을 바꾸는지 본다. 차 앞 1 km 안의
  회전·유턴·진입·이탈 안내가 추가되거나 사라지거나 다른 회전으로 바뀌면 재탐색 안내를 낸다. 같은 장소(40 m
  이내)의 같은 회전은 노드를 다시 놓아도 같은 회전으로 본다. 회전이 같아도 도로 종류(고속도로·도시고속도로·터널)가
  달라지거나 경로가 반대 방향으로 뒤집히거나 옛 길의 30 m 통로를 벗어나면 다른 도로로 가는 것이다.
- 추가된 회전이 유턴이 아니고, 그 진입 전체가 옛 길의 7 m 차로 통로 안에 머무르며, 재합륙 뒤의 진행 방향이
  옛 길과 25도 이내로 같으면 같은 길의 재그리기로 조용하다. `c5-highway-b-s3`의 gt 229321은 이 경우다.
  반대로 `c3-right-turns-ds-t1`의 gt 267783은 유턴 재합륙이고, `c2b-sharp-right-p1`의 gt 327196은 7 m
  통로를 벗어난 우회이므로 안내한다. `rail-sr120-north-m2`의 gt 86795는 같은 도로의 재그리기이고,
  `c5-highway-b-g1`의 gt 178264은 실제로 반대 방향의 새 경로이므로 전자는 조용하고 후자는 안내한다.
- 재탐색 안내는 새 경로의 회전 안내보다 먼저 선택된다. 경로가 준비된 틱에 이미 회전 안내가 나와도 재탐색 안내가
  먼저 시작된다. 다만 끝까지 기다리면 늦는 회전 안내는 기존처럼 재탐색 안내를 끊을 수 있다.
- 이전 문자의 "121개 기록, 80→82회, 9회 늦음"은 음성과 입력 파일 목록이 정해져 있지 않아 재현되지 않았다.
  아래는 2026-12-04에 복사한 185개 GTA 6 기록을 같은 입력으로 쓴 결과다. 뽀로로와 여성 음성을 모두 적었다.

| 게임 | 음성 | `fb837a7` | `8717af5` | 이번 수정 |
| --- | --- | ---: | ---: | ---: |
| GTA 6 | `snd_default_woman_kor` | 73 | 82 | 83 |
| GTA 6 | `20150514-00033` | 74 | 82 | 82 |
| GTA IV | `snd_default_woman_kor` | 5 | 8 | 8 |
| GTA IV | `20150514-00033` | 5 | 8 | 8 |

- `8717af5`에서 이번 수정으로 달라진 GTA 6 여성 음성 재탐색 82회는 같은 시각 67회, 이동 14회, 제거 1회,
  추가 2회다. 제거된 `c5-highway-b-s3` gt 229321은 같은 길 재그리기다. 추가된
  `c5-highway-b-p1` gt 489925와 `toll-barentine-east` gt 153046은 실제 유턴 이탈이다. 이동한 14회도 모두
  실제 이탈을 유지한 것이며 실제 이탈이 사라진 경우는 없다. 뽀로로는 같은 시각 70회, 이동 11회, 제거 1회,
  추가 1회이며 제거는 같은 길 재그리기이고 추가는 실제 유턴 이탈이다.
- `fb837a7`과 비교하면 GTA 6 여성 음성은 같은 시각 36회, 이동 34회, 제거 3회, 추가 13회다. 제거된
  `c4b-uturn-g2` gt 110388, `c4b-uturn-h2` gt 154400, `c4b-uturn-s2` gt 104476은 계산 중에 나온 거짓
  안내다. 추가 13회는 모두 실제 이탈이며, `c4b-uturn-as1` gt 445984은 더 이른 실제 이탈
  gt 407554로 대체됐다. 뽀로로는 같은 시각 44회, 이동 27회, 제거 3회, 추가 11회이며 제거된 세 회도 같은
  계산 중 거짓 안내와 그 실제 이탈의 중복이다. 실제 이탈 유실은 없다.
- GTA IV는 12개 기록에서 `fb837a7`의 5회가 8회가 됐다. `session-1796113736` gt 3302271은 실제 이탈
  gt 3207031로 앞당겨졌고, 나머지 네 회는 새로 실제 이탈을 안내한다. `8717af5`과 비교하면 여성 음성은
  같은 시각 5회와 이동 3회, 뽀로로는 같은 시각 7회와 이동 1회이며 제거된 실제 이탈은 없다.

재현 명령은 다음과 같다. GTA 6 입력은 위에서 복사한 185개 디렉터리를 그대로 쓴다.

```powershell
$suite = 'C:\Users\Administrator\.mixdog\data\scratch\s.8bebd27669afa6ff\suite-185'
cd E:\nabi\clones\pqpnavi-compose\gtaVI
cargo run --release -p gta6-pqpnavi --example replay_suite -- $suite snd_default_woman_kor
cargo run --release -p gta6-pqpnavi --example replay_suite -- $suite 20150514-00033
cd E:\nabi\clones\pqpnavi-compose
cargo run --release -p pqpnavi --example replay_suite -- snd_default_woman_kor
cargo run --release -p pqpnavi --example replay_suite -- 20150514-00033
```

이전 두 커밋의 수는 같은 예제를 각 worktree에 복사해 다시 셌다. 아래 명령은 현재 저장소에서 실행한다.

```powershell
foreach ($rev in 'fb837a7', '8717af5') {
  $dir = Join-Path 'C:\Users\Administrator\.mixdog\data\scratch\s.8bebd27669afa6ff' "reroute-$rev"
  git worktree add --detach $dir $rev
  $gta6Examples = Join-Path $dir 'gtaVI\crates\gta6-pqpnavi\examples'
  $gta4Examples = Join-Path $dir 'gtaIV\examples'
  New-Item -ItemType Directory -Path $gta6Examples, $gta4Examples -Force | Out-Null
  Copy-Item gtaVI\crates\gta6-pqpnavi\examples\replay_suite.rs $gta6Examples
  Copy-Item gtaIV\examples\replay_suite.rs $gta4Examples
  Push-Location (Join-Path $dir 'gtaVI')
  cargo run --release -p gta6-pqpnavi --example replay_suite -- $suite snd_default_woman_kor
  cargo run --release -p gta6-pqpnavi --example replay_suite -- $suite 20150514-00033
  Pop-Location
  Push-Location $dir
  cargo run --release -p pqpnavi --example replay_suite -- snd_default_woman_kor
  cargo run --release -p pqpnavi --example replay_suite -- 20150514-00033
  Pop-Location
}
```

각 `RECOMPUTE` 줄의 `delay`는 그 틱의 경로 점 목록이 준비된 뒤 재탐색 안내가 시작될 때까지의 시간이다.
현재 여성 음성에서 0보다 큰 GTA 6 지연은 다음과 같다. 단위는 ms다.

```text
c1-highway-a-run1 402813 303
c1-highway-a-run1 523948 202
c1-highway-a-run2 199133 606
c5-highway-b-g1 115895 617
c6-x339-tunnel-h1 68451 305
c6-x339-tunnel-h1 109332 509
c6-x339-tunnel-x1 71694 304
rail-sr120-west2-m2 69665 911
```

현재 뽀로로 음성의 0보다 큰 GTA 6 지연은 다음과 같다. 단위는 ms다.

```text
c1-highway-a-run1 405044 606
c1-highway-a-run1 523948 202
c1-highway-a-run2 201370 101
c2-city-sharp-run1 327973 2638
c4b-uturn-as1 71653 509
c4b-uturn-as2 73454 407
c4b-uturn-f1 74525 607
c4b-uturn-g2 82030 7341
c4b-uturn-h1 80879 109
c4b-uturn-noad-run2 77449 6786
c4b-uturn-run3 75583 6697
c4b-uturn-s2 67123 102
c4b-uturn-x1 113022 511
c5-highway-b-g1 117518 405
c5-highway-b-p1 695611 405
c6-x339-tunnel-h1 68552 406
c6-x339-tunnel-h1 109332 509
c6-x339-tunnel-x1 71795 405
rail-sr120-west2-m2 70778 2024
rail-sr120-west2-m2 75748 507
```

GTA IV 여성 음성 지연은 `session-1796113736` gt 3207031이 2064ms, `session-1796115291` gt 3153836이
1392ms다. 뽀로로는 `session-1796104950` gt 24950이 3120ms, `session-1796113736` gt 3207664가
2697ms, `session-1796115291` gt 3156060이 3616ms, `session-1796116593` gt 3147778이 3171ms,
`session-1796222093` gt 3773478이 2082ms다. 나머지 세 회는 0ms다.

- "새 경로" 안내는 출발 인사처럼 스피커가 빌 때까지 기다린다. 더 새로운 경로 변경만 이 안내를 대신한다. 전에는
  6 초 뒤 버려져서 운전자가 경로가 바뀐 것을 듣지 못했다(`be8dcb9`).
- 게임이 경로를 바꿀 때 옛 경로의 안내가 재생 중이면, 기다릴 수 없는 새 경로의 회전 안내가 끊고 들어간다.

일부러 그대로 둔 동작:

- 회전 안내는 긴 재탐색 안내(캐릭터 음성은 10 초 가까이 된다)를 중간에 끊는다. 끝까지 기다리면 회전 안내가
  세 번 늦은 기록이 있다.
- 새 경로에서 역주행하면 기다리던 재탐색 안내 대신 유턴 안내가 나온다. 더 급한 안내이기 때문이다.
