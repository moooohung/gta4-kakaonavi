# PqpNavi

GTA IV와 GTA 6에서 카카오내비 앱 목소리로 한국어 길안내를 제공하는 비공식 팬 모드입니다.  
이 프로젝트는 Rockstar Games 및 Kakao Mobility와 무관합니다.

- 저장소: https://github.com/moooohung/pqpnavi
- 라이선스: AGPL-3.0-or-later

## 프로젝트 구조

Rust로 작성되었으며, 한 저장소에 공용 엔진과 각 게임용 연결부가 포함되어 있습니다.

- `crates/pqpnavi-core`, `crates/navpack`: 공용 안내 엔진
- `gtaIV/`: GTA IV 연결부
- `gtaVI/`: GTA 6 연결부

## 주요 기능

아래 기능은 두 게임에 공통으로 적용되며, 해당 게임 데이터가 존재할 때만 안내가 출력됩니다.

- **단계별 경로 안내**: 게임 GPS 경로를 따라 `"1km 앞"`, `"500m 앞"`, `"잠시 후"` 등 거리별 안내와 좌·우회전, 왼쪽·오른쪽 도로, 유턴, `"이어서"` 묶어 말하기, 목적지 도착, 경로 재탐색을 안내합니다.
- **속도 기반 타이밍**: 회전 직전 안내는 현재 차량 속도를 기준으로 약 9초 전에 출력됩니다.
- **도로 및 환경 안내**: 차로 수 안내, 고속도로 입구·출구, 급커브, 터널·고가도로·지하차도, 급경사, 요금소, 안개 구간, 비가 올 때 `"미끄러운 도로입니다"` 안내를 지원합니다.
- **오디오 제어**: 게임 자체 GPS 음성을 끄고 모드 음성으로 대체하며, 게임 창이 비활성화되어 뒤로 가면 소리를 멈춥니다.
- **차량별 목소리 전환**: 플레이어 차량은 설정된 기본 목소리를 사용하고, 다른 차량에 탑승하면 차마다 무작위 목소리가 배정됩니다. `F10` 키로 현재 탑승한 차량의 목소리를 다음 목소리로 변경할 수 있습니다.

## 음성 파일 준비

이 저장소와 배포물에는 카카오내비 음성 파일이 포함되어 있지 않습니다. 음성 데이터는 Kakao Mobility의 저작물이므로 배포하지 않으며, 사용하실 음성 파일은 각자 직접 준비하셔야 합니다.

준비한 파일은 두 게임 모두 아래 경로 규칙에 따라 배치합니다. GTA IV는 `PqpNavi.asi`가 있는 폴더, GTA 6는 게임 폴더(`game_scarlett_master.exe`가 있는 폴더)가 기준 경로입니다.

- 목소리 파일: `<목소리ID>.dlc` 파일을 압축을 풀지 않고 그대로 `PqpNavi/voices/` 폴더에 넣습니다.
  - 기본 목소리 ID 예시: `snd_default_woman_kor`(여성), `snd_default_man_kor`(남성), `20150514-00033`(뽀로로)
- 효과음 파일: 안내 효과음 3개를 각각 `snd_0.mp3`, `snd_3.mp3`, `snd_5.mp3` 이름으로 `PqpNavi/voices/effects/` 폴더에 넣습니다. 각 효과음이 나는 곳은 [docs/effects.md](docs/effects.md)에 있습니다.
- 표시 이름 설정 (선택): `PqpNavi/voices/voices.tsv` 파일에 한 줄에 하나씩 `목소리ID<탭>표시 이름` 형식으로 적어 두면 게임 내에서 해당 이름으로 표시됩니다. 파일이 없거나 목록에 없는 항목은 목소리 ID가 그대로 표시됩니다.

## 설치 방법

### GTA IV

1. 저장소 루트에서 32비트 Windows 타깃으로 빌드합니다.
   ```bash
   cargo build --release --target i686-pc-windows-msvc -p pqpnavi
   ```
2. 생성된 `target/i686-pc-windows-msvc/release/pqpnavi.dll` 파일의 이름을 `PqpNavi.asi`로 변경합니다.
3. ASI 로더(예: FusionFix의 `plugins` 폴더)가 인식하는 위치에 `PqpNavi.asi`를 복사합니다.
4. 같은 폴더에 `PqpNavi/voices/` 디렉터리를 만들고 위에서 준비한 음성 파일과 효과음을 넣습니다.

### GTA 6 (실험 단계)

> 주의: Foxhound, Mandy, Leila 엔진으로 `game_scarlett_master.exe`를 실행하는 환경에서만 동작합니다. 실행 파일의 SHA-256 해시가 `E95020B2FA4A721DB3DF59FDECF75621730AC559D8835252F6C3B658D5A08993`와 일치하지 않으면 동작하지 않습니다.

세 엔진 모두 같은 게임 폴더(`game_scarlett_master.exe`가 있는 폴더)에 한 번만 설치하면 됩니다.

1. `gtaVI` 디렉터리에서 모드 DLL과 설치기를 빌드합니다.
   ```bash
   cd gtaVI
   cargo build --release
   ```
   `gtaVI/target/x86_64-pc-windows-msvc/release/`에 `gta6_pqpnavi.dll`과 `gta6-install.exe`가 생성됩니다.
2. `gtaVI/title-proxy` 디렉터리에서 프록시 DLL을 빌드합니다.
   ```bash
   cd title-proxy
   cargo build --release
   ```
   `gtaVI/title-proxy/target/x86_64-pc-windows-msvc/release/gta6_title_proxy.dll`이 생성됩니다.
3. `gta6_title_proxy.dll`과 `gta6_pqpnavi.dll`을 `gta6-install.exe`와 같은 폴더에 두고 설치기를 실행합니다.
   ```bash
   gta6-install install <게임 폴더>
   ```
   DLL 경로를 직접 지정하여 실행할 수도 있습니다.
   ```bash
   gta6-install install <게임 폴더> <프록시 DLL> <PqpNavi DLL>
   ```
   설치기는 게임 폴더의 `libHttpClient.GDK.dll`을 중계용 DLL로 교체하고 원본은 `libHttpClient.GDK.orig.dll`로 백업하며, PqpNavi를 `PqpNavi6.dll`로 복사합니다. 여러 번 실행해도 결과는 같으며, 게임 업데이트로 원본 파일이 복원되면 설치기를 다시 실행하면 됩니다.
4. 게임 폴더에 `PqpNavi/voices/` 디렉터리를 만들고 준비한 음성 파일과 효과음을 넣습니다. 설정 파일(`PqpNavi.ini`)과 로그(`PqpNavi.log`)도 같은 게임 폴더에 위치합니다.

모드를 제거할 때는 아래 명령어를 실행합니다.

```bash
gta6-install uninstall <게임 폴더>
```

## 설정 파일 (`PqpNavi.ini`)

게임을 실행하면 모드 파일 옆에 `PqpNavi.ini`가 자동으로 생성됩니다.

| 항목 | 설명 | 기본값 |
| :--- | :--- | :--- |
| `owned_voice` | 플레이어 차량에 적용할 목소리 ID | `20150514-00033` (뽀로로) |
| `volume` | 안내 음량 (`0`~`100`) | `65` |
| `switch_key` | 목소리 전환 단축키 (가상 키 코드) | `0x79` (`F10`) |
| `speed_limit_kmh` | 과속 경고 기준 일반도로 제한속도 (GTA 6은 도로마다 게임이 정한 제한속도를 쓰고, 골목·주차장처럼 제한속도가 없는 길에서만 이 값을 씀) | `80` |
| `highway_speed_limit_kmh` | 과속 경고 기준 고속도로 제한속도 (GTA 6은 도로마다 게임이 정한 제한속도를 씀) | `110` |

## 개발 및 참고 문서

- **테스트 실행**
  - 공용 크레이트: 저장소 루트에서 `cargo test --workspace`
  - GTA IV (32비트): 저장소 루트에서 `cargo test --workspace --target i686-pc-windows-msvc`
  - GTA 6: `gtaVI/` 폴더에서 `cargo test --workspace`
- **GTA IV 실주행 테스트**: 저장소 루트에서 `cargo build --release -p pqpnavi --bin pqpnavi-test-launch`로 테스트 실행기를 빌드합니다. `target/i686-pc-windows-msvc/release/pqpnavi-test-launch.exe`와 `gtaIV/tools/PqpNavi-test.bat`을 `GTAIV.exe` 옆에 두고 `_pqpnavi-test/PqpNavi.test.ini`(코스 설정)를 준비해 실행합니다. GTA 6 엔진이 종료된 뒤 GTA IV를 최소화·비활성 상태로 시작하고, PqpNavi가 로드 시점부터 종료까지 게임 창이 활성화되지 못하게 막아 포커스와 키보드를 가져가지 않습니다. 포커스를 한 번이라도 가져가면 실행기가 실패로 끝납니다. 사용자 설정은 종료 후 복원합니다. `_pqpnavi-test/last-focus.log`에 포커스 변경과 키보드 이벤트 수를, `_pqpnavi-test/last-run.log`에 주행 로그를 남깁니다. 주행 로그는 `cargo run --example cuecheck`(실행별 도착·경로 유지·안내 판정)과 `cargo run --example roadmarks`(분기·차로 데이터)로 확인합니다.
- **알게 된 내용 정리**: `docs/README.md`
- **GTA 6 분석 근거**: `gtaVI/docs/gta6-evidence.md`, `gtaVI/docs/gta6-natives.md`
- **서드파티 고지**: `gtaVI/THIRD_PARTY_NOTICES.md` (`gta6master`, MIT 라이선스; SixNG, GPL-3.0)
