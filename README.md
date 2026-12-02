# PqpNavi

GTA IV와 GTA 6에서 카카오내비 앱 목소리로 한국어 길안내를 제공하는 비공식 팬 모드입니다.  
이 프로젝트는 Rockstar Games 및 Kakao Mobility와 무관합니다.

- 저장소: https://github.com/moooohung/pqpnavi
- 라이선스: AGPL-3.0-or-later

## 프로젝트 구조

Rust로 작성되었으며, 한 저장소에 공용 엔진과 각 게임용 연결부가 포함되어 있습니다.

- `crates/pqpnavi-core`, `crates/navpack`: 공용 안내 엔진
- `crates/pqpnavi`: GTA IV 연결부
- `gta6/`: GTA 6 연결부

## 주요 기능

아래 기능은 두 게임에 공통으로 적용되며, 해당 게임 데이터가 존재할 때만 안내가 출력됩니다.

- **단계별 경로 안내**: 게임 GPS 경로를 따라 `"1km 앞"`, `"500m 앞"`, `"잠시 후"` 등 거리별 안내와 좌·우회전, 왼쪽·오른쪽 도로, 유턴, `"이어서"` 묶어 말하기, 목적지 도착, 경로 재탐색을 안내합니다.
- **속도 기반 타이밍**: 회전 직전 안내는 현재 차량 속도를 기준으로 약 9초 전에 출력됩니다.
- **도로 및 환경 안내**: 차로 수 안내, 고속도로 입구·출구, 급커브, 터널·고가도로·지하차도, 급경사, 요금소, 안개 구간, 비가 올 때 `"미끄러운 도로입니다"` 안내를 지원합니다.
- **오디오 제어**: 게임 자체 GPS 음성을 끄고 모드 음성으로 대체하며, 게임 창이 비활성화되어 뒤로 가면 소리를 멈춥니다.
- **차량별 목소리 전환**: 플레이어 차량은 설정된 기본 목소리를 사용하고, 다른 차량에 탑승하면 차마다 무작위 목소리가 배정됩니다. `F10` 키로 현재 탑승한 차량의 목소리를 다음 목소리로 변경할 수 있습니다.

## 음성 파일 준비 (필수: 직접 덤프)

> **주의: 이 저장소와 배포물에는 카카오내비 음성 파일이 포함되어 있지 않습니다.**  
> 음성 데이터는 Kakao Mobility의 저작물이므로 배포하지 않습니다. 사용자가 본인 기기의 카카오내비 앱에서 직접 파일을 추출하여 배치해야 모드가 동작합니다.

1. 루팅된 안드로이드 기기 또는 루트 권한이 있는 에뮬레이터(예: MuMu Player)에 카카오내비 앱을 설치하고, 사용할 목소리를 앱 내에서 한 번씩 선택해 내려받습니다.
2. 앱 데이터 경로 `/data/data/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent/*.dlc` 파일을 PC로 복사합니다. (예: `adb`에서 `su -c`로 `/sdcard`에 복사한 뒤 `adb pull`로 가져오기)
3. 복사한 `<목소리ID>.dlc` 파일을 모드 폴더 내 `PqpNavi/voices/` 경로에 그대로 넣습니다. 압축은 풀지 않습니다.
4. **효과음 추출**: 카카오내비 APK 내부의 `res/raw/snd_0`, `snd_3`, `snd_5` 파일을 추출하여 `PqpNavi/voices/effects/` 경로에 각각 `snd_0.mp3`, `snd_3.mp3`, `snd_5.mp3` 이름으로 넣습니다.
5. **(선택) 목소리 이름 지정**: `PqpNavi/voices/voices.tsv` 파일을 만들고 한 줄에 하나씩 `목소리ID<탭>표시 이름` 형식으로 작성하면 지정한 이름으로 표시됩니다. 파일이 없으면 목소리 ID로 표시됩니다.

**기본 목소리 ID 예시**
- `snd_default_woman_kor`: 여성
- `snd_default_man_kor`: 남성
- `20150514-00033`: 뽀로로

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

> **주의**: Xbox Series용 실행 파일(`game_scarlett_master.exe`)을 Foxhound 호환 계층을 통해 PC에서 실행하는 환경에서만 동작합니다. 실행 파일의 SHA-256 해시가 `E95020B2FA4A721DB3DF59FDECF75621730AC559D8835252F6C3B658D5A08993`와 일치하지 않으면 동작하지 않습니다.

1. `gta6/` 디렉터리로 이동하여 빌드합니다.
   ```bash
   cd gta6
   cargo build --release
   ```
2. 생성된 `gta6/target/release/gta6_pqpnavi.dll` 파일의 이름을 `xinput1_4.dll`로 변경합니다.
3. `xinput1_4.dll`을 `game_scarlett_master.exe`와 같은 폴더에 둡니다.
4. 같은 폴더에 `PqpNavi/voices/` 디렉터리를 만들고 준비한 음성 파일과 효과음을 넣습니다.

## 설정 파일 (`PqpNavi.ini`)

게임을 실행하면 모드 파일 옆에 `PqpNavi.ini`가 자동으로 생성됩니다.

| 항목 | 설명 | 기본값 |
| :--- | :--- | :--- |
| `owned_voice` | 플레이어 차량에 적용할 목소리 ID | `20150514-00033` (뽀로로) |
| `volume` | 안내 음량 (`0`~`100`) | `50` |
| `switch_key` | 목소리 전환 단축키 (가상 키 코드) | `0x79` (`F10`) |
| `speed_limit_kmh` | 과속 경고 기준 일반도로 제한속도 | `80` |
| `highway_speed_limit_kmh` | 과속 경고 기준 고속도로 제한속도 | `110` |

## 개발 및 참고 문서

- **테스트 실행**
  - 공용 크레이트: 저장소 루트에서 `cargo test --workspace`
  - GTA IV (32비트): 저장소 루트에서 `cargo test --workspace --target i686-pc-windows-msvc`
  - GTA 6: `gta6/` 폴더에서 `cargo test --workspace`
- **GTA 6 분석 근거**: `gta6/docs/gta6-evidence.md`, `gta6/docs/gta6-natives.md`
- **서드파티 고지**: `gta6/THIRD_PARTY_NOTICES.md` (`gta6master`, MIT 라이선스)
