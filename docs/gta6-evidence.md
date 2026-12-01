# GTA 6 (`game_scarlett_master.exe` / `victory.exe`) 연결부 정적 리버싱 근거 정리

작성 기준: `g:\Games\GTA.6.Recomp-InsaneRamZes` 정적 바이너리(`game_scarlett_master.exe`, `victory.exe`) 및 RPF9 아카이브(`common.rpf`, `data.rpf`, `levels.rpf`, `navmeshes.rpf`)를 `crates/gta6-recon`으로 분석한 결과이다.

표기 원칙:
- **`[확인됨]`**: 디스어셈블리(RVA)·RPF9 바이너리·GXT 텍스트에서 직접 확인한 주소, 해시, 오프셋, 구조체 레이아웃.
- **`[추정]`**: 코드 분기나 RAGE 관례상 유력하나 인게임 런타임 메모리 값으로 최종 확정이 필요한 항목 (7장 체크리스트에 수록).
- **`[없음]`**: 323,915행 영어 GXT, 바이너리 문자열/해시, `levels.rpf` 월드 엔티티 검색에서 존재하지 않음이 확인된 항목.

---

## 0. 바이너리·로더·네이티브 체계

| 항목 | 상태 | 근거 (`natives` / `게임 파일` / `메모리`) | 세부 내용 |
| :--- | :--- | :--- | :--- |
| 실행 구조 (`victory.exe` + `game_scarlett_master.exe`) | `[확인됨]` | `게임 파일` / PE import | 콘솔 리컴파일 x64 PC 포팅 구조. `victory.exe`의 non-KnownDLL import는 `xinput1_4.dll`, `winmm.dll`, `d3dcompiler_47.dll`, `hid.dll`, `dxgi.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`. |
| 프록시 DLL 진입점 (`xinput1_4.dll` 또는 `winmm.dll`) | `[확인됨]` | `게임 파일` / PE import | GTA IV의 ASI 로더 대신 `xinput1_4.dll`(또는 `winmm.dll`) 프록시 DLL을 게임 디렉터리에 배치하면 `victory.exe` 기동 시 자동 로드된다. 단, 본 DLL이 `game_scarlett_master.exe` 모듈 베이스를 동적으로 조회해야 한다. |
| 전통적 GTA V / RDR2 64-bit 네이티브 해시 테이블 | `[없음]` | `natives` / `game_scarlett_master.exe` | 기존 RAGE/GTA5/RDR2 64-bit 네이티브 해시 10종(GPS·차량·날씨·플레이어 관련) 전부 미발견. 네이티브 등록 테이블/스크립트 문자열이 스트립·변형되어 있으므로 메모리 직접 읽기(read-only 포인터 추적) + 최소 설정 오버라이드를 사용한다. |
| 해시 함수 `atStringHash` (`0x4fc2180`) | `[확인됨]` | `메모리` RVA `0x4fc2180` | `0x165d0f4` 등에서 호출되는 표준 seed-0 JOAAT 해시. |
| 일시정지 / 메뉴 이벤트 바인딩 | `[추정]` | `메모리` RVA `0x4d64125` (`"onPause"`), `0x4d6412b` (`"onResume"`) | `"onPause"` 문자열 참조는 UI 콜백 등록(`0x4d64110`)에 존재. 프레임 루프 틱 중 실제 Pause 플래그 주소는 런타임 프로브로 확정 필요. |

---

## 1. 게임 GPS 경로점, 목적지, 경로 재계산 감지

| 항목 | 상태 | 근거 (`메모리` RVA / 오프셋) | 세부 내용 |
| :--- | :--- | :--- | :--- |
| `CGpsManager*` 싱글턴 | `[확인됨]` | RVA `0x7BC7E88` (정적 인스턴스 `0x7457D40` at `0x583ffc4`, getter `0x9370d0`) | `[base + 0x7BC7E88]` -> `CGpsManager*`. |
| `CGpsSlot` 배열 (4슬롯) | `[확인됨]` | `[CGpsManager + 0x30]`, stride `0x2FB90` (`0x936f29`, `0x2a79100`, `0x2a7b000..0x2a7b120`, `0x2a7ad20`) | 4슬롯(`+0`, `+0x2FB90`, `+0x5F720`, `+0x8F2B0`). **Slot 0 = 플레이어 웨이포인트(보라색 경로)**, 슬롯 1~3 = 미션/보조 GPS. |
| 경로점 개수 (`num_points`) | `[확인됨]` | `[slot + 0x10]` (`i32`, 최대 `0x9FF` = 2559) | `0x2a778a0`, `0x2a79ac0`, `0x5421400` 래퍼(`{ *slot, slot+0x10, slot+0x2F990 }`)에서 확인. |
| 턴 정보 배열 (`turn_count`, `turns`) | `[확인됨]` | `[slot + 0x74]` (`u32`), `[slot + 0x78]` (`*const GpsTurn`, 16B stride) | `0x2a77830`, `0x2a77820`, `0x2a7b3b2..0x2a7b43d`. 16B 구조체 내 `maneuver_lo \| (dir_hi << 32)` 포함. 보조 `0x50`B 엔트리 포인터 `[slot + 0x84]` / `[slot + 0x88]`. |
| 웨이포인트 월드 좌표 배열 | `[확인됨]` | `[slot + 0xA0]` (`[f32; 4][2560]`, `(slot+0x10)+0x90`) | `0x2a79a00` 복사 함수 등에서 `[slot + 0xA0 + i*16]` 읽기 확인. |
| 누적 경로 거리 배열 | `[추정]` | `[slot + 0xFAAC]` vs `[slot + 0xFABC]` (`0x2a777e0` vs `0x2a79b07`) | `[slot + 0x2FA78] - cum[node]` 패턴. `0x2a777e0`에서는 `[slot + idx*4 + 0xFAAC]`, `0x2a79b07`에서는 `slot+0x10` 기준 오프셋을 사용하므로 런타임에서 `0xFAAC` / `0xFABC` 중 정확한 시작점을 검증 필요. |
| 노드 ID / 플래그 배열 | `[확인됨]` | `(slot+0x10) + 0x122B0` (`u64[2560]`), `(slot+0x10) + 0x172B4` (`u8[2560]`, `0x2a77f26`) | `[slot + 0x17CC8]` (`u8` 플래그: `bit 0` `0x2a7b9a7`, `bit 1` `0x2a5d06d`). |
| 슬롯 활성/상태 및 목적지 좌표 | `[확인됨]` | `[slot + 0x2F990]` (`u8 state`: `0`=비활성, `!=0`=유효, `3`=도착/특수), `[slot + 0x2F991]` (`u8 active`), `[slot + 0x2F9A0]` (`[f32; 4] dest_pos`) | `0x2a7b5f0`, `0x2a79100`, `0x5421400`. |
| 경로 계산 / 재계산 감지 | `[확인됨]` | `[slot + 0x2FA10]` (`u8 calc_state`: `2`=계산 중), `[slot + 0x2FA14]` (`u8 dirty_recalc`) | `0x2a77f90`, `0x2a7ad89`. `calc_state == 2` 또는 `dirty_recalc != 0`, 그리고 경로점 시퀀스/해시(`0x122C0`) 급변으로 재계산 감지 가능. |
| 다음 회전 거리 및 총 남은 거리 | `[확인됨]` | `[slot + 0x2FA70]` (`f32` dist to next turn), `[slot + 0x2FA74]` (`f32` extra), `[slot + 0x2FA78]` (`f32` remaining length) | `0x2a77880`에서 `+0x2FA70 + +0x2FA74 + +0x2FA78` 합산, `0x2a7b404`에서 `+0x2FA70` 임계 비교. |

---

## 2. 도로 데이터 (교차로, 고속도로·터널, 방향별 차로 수, 신호등, 도로명)

### 2.1 `CPathFind` / `CPathRegion` / `CPathNode` / `CPathLink`

| 항목 | 상태 | 근거 (`메모리` / `게임 파일`) | 세부 내용 |
| :--- | :--- | :--- | :--- |
| `CPathFind*` 싱글턴 & 리전 그리드 | `[확인됨]` | RVA `0xA9E88C0` (`0x165d0b0`, `0x1dc4d0`, `0x5794b97`), `levels.rpf/#1456` | `CNodeAddress` = `u32` (`region = addr & 0xFFFF`, `node_idx = addr >> 16`). `region <= 0x12BF` (4,800 리전 = `60 × 80` 그리드). `nodes-stats` 실측 결과 리전 1칸 크기 **512 m × 512 m** (`x ≈ (col-30)*512`, `y ≈ (row-40)*512`). |
| 리전 파일(`nodes%d`) & 포인터 테이블 | `[확인됨]` | `[CPathFind + 0xC30 + region*8]` -> `CPathRegion*`, `[CPathFind + 0x12B548 + region*4]` (리소스 핸들), `[CPathFind + 0x131F18]` (`u8` 로드 플래그) | `0x165d0b0` (`"nodes%d"`, `0x6784ff7`). `levels.rpf/#1456`에 **784개 `nodes%d` (`0DRP`)** 수록. `nodes-stats`에서 770개 리전 파싱: 총 **215,952 노드 / 449,531 링크**. |
| `CPathRegion` 헤더 | `[확인됨]` | `+0x00`: `CPathNode*` (`0DRP` 블록 `0xa2a107f9`, stride `0x34`), `+0x08`: `u16 m_numNodes`, `+0x10`: `CPathLink*` (`0DRP` 블록 `0x7177e247`, stride `0x20`) | `0x1dc530..0x1dc8c0`, `nodes1396..1398.bin` 실물 대조로 검증. |
| `CPathNode` (`0x34` = 52B) 좌표·인덱스·링크 범위 | `[확인됨]` | `+0x00..+0x08`: `f32 x, y, z`, `+0x14`: `u32 CNodeAddress`, `+0x26`: `i16 base_link_idx`, `+0x2C`: `u8 num_links` | `nodes1396.bin` `n[0]=(-6689.5,-8389.5,0.3)`, `0x1dc655`, `0x1dc846..0x1dc85a`. 교차로는 `num_links >= 3` (`215,952` 노드 중 `node +0x2A` 값 분포 `{1:163126, 2:2926, 3:27891, 4:16143, 5:4235, 6:1444, 7:187}`과 `num_links` 확인). |
| `CPathNode` 도로 등급 / 플래그 / 신호등 후보 | `[부분 확인]` | `+0x0C`: `u32 flags`, `+0x2B`: `u8 node_type/road_class` (`0..13`), `+0x2D`, `+0x2E`, `+0x2F`, `+0x30`: `u32 area_mask` | `0x5261280`에서 `+0x0C & 0x40` 차단, `+0x2B` 비트셋 검사, `+0x30` `0x4def740` 검사 확인. `nodes-stats`에서 `+0x0C` 활성 비트(22종: `0..6,8,12,13,17,19..26,29..31`), `+0x2B`(`0..13`), `+0x2D`(`0..15`), `+0x2E`(`0, 249..255`), `+0x2F`(`1..27`) 분포 추출. **고속도로·터널·신호등 개별 비트 매핑은 `[추정]`(런타임/고속도로·터널 리전 교차 검증 필요).** |
| 동적 노드 오버라이드 SwissTable | `[확인됨]` | `[0xA1E78D0]` (크기), `[0xA1E78D8]` (버킷 stride `0x610`, 엔트리 `0x60`B), `0x1dc6c1..0x1dc909` | 현재 `CNodeAddress` 키로 동적 차단/신호등 등 오버라이드 조회 (`0x530aaa0`). |
| `CPathLink` (`0x20` = 32B) **방향별 차로 수** | `[확인됨]` | `+0x00` `from_addr`, `+0x04` `to_addr`, **`+0x1A` `u8 lanes_backward` (`0..6`), `+0x1B` `u8 lanes_forward` (`0..6`)** | `0x52612f4`에서 `[link + 0x1B] == 0`이면 정방향 진입 차단! `nodes-stats` 449,531 링크 실측 분포도 `+0x1A`와 `+0x1B` 모두 `0..6` (`1`: ~33.2만, `2`: ~1.9만, `3`: ~3,046, `4`: ~327, `5`: 11, `6`: 2)으로 완벽히 대칭. |
| `CPathLink` 링크 플래그·기타 | `[부분 확인]` | `+0x14`: `u32 link_flags`, `+0x18`: `u8` (`0..28`), `+0x19`: `u8` (`0`/`1`, `4193`개), `+0x1C`/`+0x1E`: 거리·메타 | `0x52612fa`에서 `+0x14 & 4` 차단 확인. `nodes-stats`에서 `+0x14` 활성 비트 `0,1,3,4,5,6,7,10` 확인. |
| 도로명 해시 및 문자열 조회 | `[확인됨 / 매핑 추정]` | `node + 0x20` (`u32 street_hash`, `63,168 / 215,952` 노드 비영), `0x2a7b4d2` -> `0xad63c0` -> `0x47e790` / `0x22fd830` (`[0x9E24DB8]`), 보조 스트리트 오디오 `[0x7C32790]` (`0x2a791a0`) | 정적 `.bin` 내 `0xad657a68` 등 해시는 `gxt_en.tsv` 323,915행의 *텍스트* JOAAT와 직접 일치하지 않으므로 GXT *라벨 키* 또는 런타임 `[0x9E24DB8]`/`GXT` 조회 결과로 확정 필요 (`[추정]`). |

### 2.2 GTA 6(Leonida) 고속도로·간선도로·터널 이름 (`data.rpf/#24` 영어 GXT 검증)

`data.rpf/#24` (`hash=3521c103`, 323,915행)에서 추출한 913개 도로명 후보 중 고속도로(`FREEWAYS`) 판정 및 터널 식별에 해당하는 검증 목록(`[확인됨]`):
- **Interstate / US / County Route**: `Interstate 27`, `Interstate 35`, `Interstate 45`, `Interstate 97` (`East` / `West`), `Interstate 297`, `Interstate 404`, `US Route 82`, `US Route 628`, `County Route 62`
- **Highway / Parkway**: `Sunbelt Hwy` (`- A` / `- B` / `- C`), `Mariner's Hwy` / `Mariner's Highway`, `Moonstone Hwy`, `Flamingo Pkwy` (`North` / `South`), `Omega Pkwy` / `Omega Parkway`, `Ocala Parkway`
- **Freeway**: `Southside Freeway`, `Peacock Bay Freeway`, `Decor District Freeway`, `Dock Coal Company Freeway`
- **Causeway**: `Atlantic Causeway`, `Keylime Causeway`, `Lento Causeway`, `MacAlister Causeway`, `Permit Causeway`, `Admiral Cswy`, `Emeline Cswy`, `Milano Cswy`, `Rialto Cswy`
- **Tunnel**: `Port Vice City Tunnel`, `Grayson Rail Tunnel`
- 참고: GTA IV 판의 접미어 제외 규칙(`Lane`, `Street`, `Avenue`, `Road`, `Boulevard`, `Drive`, `Court`, `Way` 등 일반 시내 도로 제외 + `Crime and Consequence` / `Highway` / `Freeway` / `Interstate` / `Pkwy` / `Cswy` / `Hwy` 규칙)을 그대로 적용 가능.

---

## 3. 차량 정보 (위치, 방향, 속도, 플레이어 소유 차 판별)

| 항목 | 상태 | 근거 (`메모리` / `게임 파일`) | 세부 내용 |
| :--- | :--- | :--- | :--- |
| 로컬 플레이어 `CPed*` | `[확인됨]` | RVA `0xAB56E38` (`[base + 0xAB56E38]`, `.text` 1,787회 참조) | 플레이어 `CPed*` 싱글턴 포인터. 보조 상태 래퍼 `[0x74FC260]` (`+0x420` `[f32;4]` 위치, `+0x490` 캐릭터 ID `Jason`/`Lucia`). |
| 엔티티 GUID & 탑승 차량 `CVehicle*` | `[확인됨]` | `[ped + 0x9C]` (`u32 guid`), `0x4dd7540(guid)` / `0x4dd7510(guid)` (`0xABBEEE8` comp `0x47`), `0x24de530` | `[comp + 0x10] & 0x20` = 탑승 중 플래그, `[comp + 0x898]` = `CVehicle*`. `0x24de530`에서 `CVehicle::IsOfType` (`0xF820AAA9` = `joaat("cvehicle")`) 확인. |
| 엔티티 / 차량 월드 위치 (`x, y, z`) | `[확인됨]` | `[entity + 0x70]` (`[f32; 4]`) | `0x0003c9d3` 등에서 직접 읽기 확인. |
| 차량 방향 (전방 벡터 / 헤딩) | `[부분 확인]` (CPed 런타임, 7.1장) | `[entity + 0x40..+0x6F]` (RAGE `mat34V` 기준 `+0x50` forward 또는 `+0x40` right/`+0x50` forward) | `+0x70`이 `mat34V`의 `col3`(위치)이므로 `+0x40, +0x50, +0x60`이 기저 벡터일 가능성 높음. 런타임에서 차량 회전 시 `(right, forward, up)` 축 검증 필수. |
| 차량 속도 벡터 / 스칼라 속력 | `[추정]` | `0x4dd12a0` -> `0x4dd1420` (컴포넌트 `0x40000`, `[0xABBDFE4]`, `[0xABBDFF0]`, `[0xABBE000]`) | 물리 콜라이더/컴포넌트 내부 오프셋 또는 위치 차분 기반 속도(fallback) 확인 필요. 1차 프로브에서 `[0xABBE000]` 경로와 `pos` 차분(또는 `CVehicle` 물리 속도 오프셋) 대조 검증. |
| 플레이어 소유 차 (개인 차량) 판별 | `[부분 확인 / 추정]` | GXT `"Jason's current personal vehicle"`, `"Lucia's current personal vehicle"` (`[확인됨]`); 메모리 `0x26df540`, `0x4e238f0`, `0x4da28f0`, `0x4eb37f0` | `0x4e238f0(guid)`: `ecx = guid & 0x1FFFF`, `byte[[0x7C331C8] + ecx] & 2` (`0x4da28f0`: `& 3 == 2`). 또한 `0x26df540`에서 `0x4f3a1d0(guid)` (`+0x14C0 != -1`) 및 `0x4eb37f0`(`+0x44` 핸들 배열 -> `[0xABB6918]`)가 개인 차량 슬롯 관리와 연관. 실제 Jason/Lucia 개인 차량과 탈취 차량 사이에서 `bit 1`(`& 2`) 분별 여부를 런타임 검증. |

---

## 4. 게임 기본 GPS 음성 끄기 및 날씨(안개) 읽기

| 항목 | 상태 | 근거 (`메모리` / `게임 파일`) | 세부 내용 |
| :--- | :--- | :--- | :--- |
| 기본 GPS 음성 끄기 (오버라이드) | `[확인됨]` | `0x2a792b0`, `0x2a792c0`, `0x2a7b2c0`, GXT `"GPS Voice"` (`Voice`, `Voice 2`), `"GPS Turn Indicators"` | `[CGpsManager + 0x198]` -> `0x2a792b0`가 `+0x08` (`CGpsManager + 0x1A0`)에 `1`(오버라이드 활성), `+0x0C` (`CGpsManager + 0x1A4`)에 설정 값을 기록.<br>`0x2a7b2c0` 분기 분석: `ebx < 2` (`r12b`: 음성 `Voice`/`Voice 2` 송출, `vtable +0x10`) 및 `(ebx & ~2) == 0` (`r13b`: `0` 또는 `2` 턴 인디케이터 송출, `vtable +0x08`).<br>따라서 **`*(u8*)(mgr + 0x1A0) = 1; *(u32*)(mgr + 0x1A4) = 3;`** 을 쓰면 두 출력 경로 모두 차단되어 기본 GPS 음성 및 턴 알림이 완전히 꺼진다. (오버라이드 미사용 시 기본 설정은 `0x937140` = `[0xAAD3CE0] -> vtable +0x48`에서 조회). |
| 날씨 / 안개(Fog) 읽기 | `[확인됨]` | `0xAB45E80`..`0xAB46198` (`CWeather`) | 보간 계수 `*(f32*)(base + 0xAB46198)`: `> 0.5`이면 next 인덱스 `[0xAB45E80 + 0x314]`, 아니면 prev 인덱스 `[0xAB45E80 + 0x310]`.<br>테이블 `[0xAB45EB8]` (stride `0x38`) -> `+0x28` params 포인터 -> **`+0x20` fog intensity (`f32 > 0.5` -> 안개 판정, `0xd61bde01`)**, `+0x18` rain (`> 0.0f`). |

---

## 5. 요금소·단속 카메라 등 지도 데이터

| 항목 | 상태 | 근거 (`게임 파일` / `world-scan`) | 세부 내용 |
| :--- | :--- | :--- | :--- |
| 요금소 (Toll Booth) | `[확인됨]` (기능 존재) / `[미확정]` (정적 월드 좌표) | `data.rpf/#24` 영어 GXT (`"Pay Toll (~1$~)"`, `"Road Tolls Paid"`, `"Toll Charge"`), `data.rpf/#602/886` (`PROG_STAT_CASH_TOLLBOOTH`), `common.rpf/#222` (`ds_18_toll_booth_attendant_1..3`, `ma_mar_01_toll_booth_attendant_1..3`, `port_parking_toll_booth_security_1..4`) | 게임 내 유료 요금소 시스템은 확실히 존재. 다만 `levels.rpf` 전체 스캔(`0DRPz=103,672`, `CMapData=10,981`, `entities=819,622`)에서 추정 아키타입명 63종으로 해시 매칭한 결과는 `0`건이었음(`.#typ` 해시 사전 또는 인게임 `Pay Toll` 근접 노드로 실제 좌표 수집 필요). |
| 과속 / 신호 단속 카메라 | `[없음]` | `data.rpf/#24` (323,915행 GXT), `levels.rpf` `world-scan` | 323,915행 영어 GXT에 `speed camera` / `speed trap` / `red light camera` 관련 게임플레이 문자열 **0건**(`camera`는 사진기, CCTV, 보안카메라, 시네마틱 카메라만 존재), `levels.rpf` 스캔도 `0건`. **"GTA 6에 실제로 있는 것만 쓴다"** 규칙에 따라 단속 카메라 안내는 구현하지 않는다. |

---

## 6. Leonida 지도 크기 실측 및 GTA 6 `Stages` 거리 조정안

- **실측 범위**:
  - `nodes-stats` (`levels.rpf/#1456`, 770개 `nodes%d` / `215,952` 노드): `x = [-10,010.64 .. +4,856.22] m` (**14.87 km**), `y = [-8,645.98 .. +10,433.09] m` (**19.08 km**), `z = [-29.48 .. +401.83] m`.
  - `world-scan` (`levels.rpf`, `10,981` `CMapData` / `819,622` 엔티티): `x = [-10,208.0 .. +3,552.0] m` (13.76 km), `y = [-8,672.0 .. +10,209.8] m` (18.88 km).
- **GTA IV (`gta4-pqpnavi`) 대비 스케일 비교**:
  - GTA IV Liberty City(약 `4.5 km × 4.5 km`) 대비 Leonida 도로망은 가로 ~3.3배, 세로 ~4.2배(면적 약 14배). 다만 고속도로 나들목 간격과 최고 시속 체감은 대략 **1.5x ~ 2.0x** 규모이다.
- **GTA 6 `Stages` 초기 제안값** (`pqpnavi-core` `GameProfile`용):
  - **시내(City) `Stages`** (GTA IV 기본 대비 ~1.5x): `500 m` / `1000 m` / `2000 m` 수준이 아니라 기존 `pqpnavi-core` 시내 단계 거리(`200 / 350 / 600` 등)를 **~1.5배** 상향(예: 첫 예비 안내 `1000 m` -> `1500 m` 또는 `600 / 300 / 150` 계층을 교차로 밀도에 맞춰 조정; `pqpnavi-core` 기본 프로필 수치 확인 후 Phase 4에서 정확 매핑).
  - **고속도로(Highway) `Stages`**: 나들목 간 거리가 긴 Leonida Interstate 특성상 ~1.75x ~ 2.0x 상향(`2000 m -> 3000 m`, `1000 m -> 1500 m`, `500 m -> 800 m` 등, 주행 시험으로 최종 튜닝).

---

## 7. Phase 4 런타임 프로브 검증 체크리스트 (`[추정]` 항목 확정용)

Phase 4에서는 본격 구현에 앞서 최소 프로브 DLL(`xinput1_4.dll` 프록시 + `tools/PqpNavi-test.bat`)을 통해 아래 항목을 인게임 주행 로그(`game_scarlett_master.exe` 베이스 상대)로 즉시 1차 확정한다:

1. **GPS 누적 거리 오프셋 확정**: `[slot + 0xFAAC]` vs `[slot + 0xFABC]` 중 `idx = 0..num_points`에 대해 단조 증가하며 `[slot + 0x2FA78]`과 일치하는 오프셋 확정.
2. **차량 회전 행렬 & 전방 벡터**: `[CVehicle + 0x40..+0x6F]`를 `mat34V`로 덤프해 heading 각도(라디안)와 일치하는 행/열(`+0x50` forward 추정) 확정.
3. **차량 속도 벡터 / 속력**: `[0xABBE000]` 컴포넌트 `0x40000` 경로 및 `CVehicle` 인접 오프셋 vs 위치 차분(`dp/dt * 3.6 km/h`) 비교 확정.
4. **개인 차량 판별 플래그**: Jason/Lucia 개인 차량 탑승 시와 NPC 차량 탑승 시 `0x4e238f0` (`[0x7C331C8] + (guid & 0x1FFFF) & 2`) 및 `0x4eb37f0` 슬롯 값 변화 확인.
5. **도로 플래그(`고속도로`, `터널`, `신호등`) & `node + 0x20` 도로명**:
   - Interstate 97/27/404, Port Vice City Tunnel, Vice City 시내 신호등 교차로 위에서 현재 노드/링크의 `+0x0C`, `+0x2B`, `+0x2D`, `link +0x14`, `link +0x19`, `+0x20` 해시 및 `[0x9E24DB8]` 조회 문자열 덤프.
6. **일시정지(Pause) 플래그 & GPS Mute 동작**: ESC/일시정지 메뉴 진입 시 상태 플래그 탐색 및 `[CGpsManager + 0x1A0]=1, [+0x1A4]=3` 기록 시 게임 기본 GPS 음성 실제 차단 확인.
7. **요금소 위치 수집**: `Pay Toll (~1$~)` 표시 구간 통과 시 GPS 좌표 및 근처 아키타입 해시 로깅으로 실제 요금소 좌표 목록 확보.

### 7.1 Phase 4 런타임 프로브 결과 (2026-12-02, `tools/PqpNavi-test.bat` → `Foxhound.exe --play`)

`crates/gta6-pqpnavi` 의 `xinput1_4.dll` 프록시를 러너로만 띄운 실행(Foxhound 저장 설정, `PqpNavi.test.ini`: `probe_every_ms=2000`, `clock_scan=1`, `trace=1`)의 `PqpNavi.log` 에서 읽은 값이다. 예전 `victory.exe run --execute` 경로로 얻은 로그는 근거에서 뺐다. 첫 화면("계정 고르기 (Y)  PLAYER (A)")은 테스트 패드(프록시가 user 0 에 내는 가상 XInput 패드, 테스트 실행에만 존재)가 A 를 눌러 31초 만에 넘겼고, 이후 프롤로그(교도소, 이어서 사람이 직접 플레이한 구간)까지 기록됐다. 차량 탑승과 GPS 경로는 이 실행에 없었다.

| 항목 | 결과 | 근거 (로그) |
| :--- | :--- | :--- |
| 프록시 로드 / 이미지 탐색 | `[확인됨]` | `IMAGE victory-image-b99f876b74d4a77f.dll base=7FF909380000 size=B06D000` (기동 2~3초 후). `SizeOfImage >= 0x0A000000` 이고 RVA `0x6784FF7` == `"nodes%d"`. 프록시는 Foxhound가 띄우는 `victory.exe shaders`/`warm` 보조 프로세스에도 로드되지만 그쪽엔 이미지가 없어 대기만 한다. |
| `CGpsManager*` / 슬롯 배열 | `[확인됨]` | `[base+0x7BC7E88]` = `0x7FF9107D7D40` = base + `0x7457D40` (1장의 정적 인스턴스 RVA와 일치). `[mgr+0x30]` 은 힙 포인터(슬롯 배열, 인라인 아님: 인라인이면 `+0x1A0` 음소거 필드와 겹친다). 경로 없을 때 4슬롯 모두 `state=0 n=0 dest=(64000,64000,64000)`. |
| GPS 음성 끄기 쓰기 (7-6 후반) | `[부분 확인]` | Navi 시작 전 `[mgr+0x1A0],[mgr+0x1A4]` = `(0,0)`, 시작 후 `(1,3)` 로 되읽힘. 경로가 없어 게임 GPS 음성이 실제로 멎는지는 아직 못 들었다. |
| 로컬 플레이어 `CPed*`, 차량 컴포넌트 | `[확인됨]` | `guid=00460001` (`& 0x3E0000 == 0x60000`, ped 타입), 컴포넌트 `0x47` 경로(`0x4DD7540`)가 유효 포인터로 풀리고 도보 중 `[comp+0x10] & 0x20 == 0`. |
| 엔티티 행렬 / 전방 행 (7-2) | `[CPed 확인됨]` / 차량 `[추정]` | `[ped+0x40/+0x50/+0x60]` 이 정규직교, `(+0x40 × +0x50)·(+0x60) = 1.000`, `+0x60` 의 z = 1.000. 걷는 동안 `+0x50` 의 헤딩이 이동 방향과 맞는다: `(-24.9,29.4)→(-24.2,25.2)` 이동 헤딩 -170° vs `+0x50` -172.5°/178.7°, `(-21.8,23.9)→(-18.7,24.9)` -72° vs -78.6°/-24.4°. 따라서 `+0x40` 오른쪽, `+0x50` 전방, `+0x60` 위. `CVehicle` 은 같은 `CEntity` 배치(`+0x70` 위치)라 `+0x50` 을 전방으로 쓰되 차 안에서 한 번 더 본다. |
| 날씨 테이블 | `[확인됨]` (구조) / 안개 오프셋 `[추정]` | `[0xAB46190]`/`[0xAB46194]` 이전·다음 인덱스, `[0xAB46198]` 보간(0x9E25B0 과 같음), `[0xAB45EB8]+i*0x38` 엔트리 +0 해시: `57F53C65`, `631A746F`, `5C46EF51`, `03B6A39B`, `8A190DDB`, `F5A87B65`, `CF3A0F21` (GTA V 날씨 이름과는 불일치). 실행 내내 `+0x28 → +0x20` fog = 0, `+0x18` rain = 0. 안개 날씨에서 fog > 0.5 가 되는지는 미확인. |
| `CPathFind` 리전 / 노드 / 링크 | `[확인됨]` | `[base+0xA9E88C0]` 힙 포인터, `+0xC30` 테이블에 플레이어 주변 13~82개 리전이 스트리밍된다. 플레이어 위치 `(x,y)` 의 리전 = `(⌊y/512⌋+40)*60 + ⌊x/512⌋+30` (2369, 2370, 2429 = `0x941`, `0x97D`). `CNodeAddress` 로 다시 찾은 노드가 같은 노드(`self_lookup=true`). 교도소 보행로 노드 체인 `0x0010097D→0x0016097D→0x0019097D→0x001F097D`: 각 노드 `link_count=2`, 진행 방향 링크 `+0x1B = 1`, 역방향 `+0x1B = 0` (일방통행), `link +0x14 = 0x40`, 노드 `+0x0C = 0x1000/0x1100`, `+0x2B = 10`, `+0x20 = 4D83786D`. |
| 일시정지 / 게임 시계 (7-6 전반) | `[미확정]` | `.data` 를 2초마다 훑어 ms 속도로 오르는 `u32` 59개를 찾았고, 로딩·장면 전환 동안 그중 16~28개가 멎는다(`0x71336E4`, `0x7134AA0`, `0x74FA558`, `0x78AC9C8`, `0x856C6B4`, `0xA943768` 등). 일시정지 메뉴로 확정하려면 테스트 패드의 probe 동작(`pad_probe_after_ms`: Start 로 일시정지 8초 → 재개 → 4초 전진)을 넣은 실행이 하나 더 필요하다(이번 실행은 사람이 플레이 중이라 겹쳐 띄우지 않음). |
| 속력 (7-3) | 방식 변경 | 커넥터는 `CVehicle` 속도 필드 대신 0.4초 창의 위치 차분으로 속력을 낸다(미확정 오프셋에 기대지 않음). 차 안 실측 비교는 남음. |

**사람이 운전해야 남는 확인 항목** (러너로 띄운 실행에서 `PqpNavi.log` 의 `PROBE`/`ROUTE`/`T` 줄로 판정):

1. 지도에 웨이포인트를 찍으면 `PROBE slot0` 이 `cum@FAAC` 와 `cum@FABC` 를 같이 보고한다: 단조 증가하고 `worst_step_err` 가 0 에 가까운 쪽이 누적 거리 배열이다(7-1). 같은 줄의 `node0/nodeN node_to_point` 로 경로점별 `CNodeAddress`(`slot+0x122C0`) 가 그 점의 노드인지, `ROUTE ... rev=` 로 경로점 저장 순서(차→목적지인지 반대인지)도 확정된다.
2. 차에 타면 `PROBE vehicle` 의 행렬 기저(`|r| |f| |u| (rxf).u up_z hdg`) 와 `T` 줄 위치 변화로 차량 전방 행(7-2)과 위치 차분 속력(7-3)을 확인한다.
3. Jason/Lucia 개인 차량과 훔친 차를 번갈아 타며 `PROBE vehicle entity_flags/personal` 로 `[0x7C331C8][guid & 0x1FFFF] & 2` 가 개인 차량만 가르는지(7-4) 본다. 그래야 뽀로로 음성이 내 차에만 붙는다.
4. Interstate·터널·신호 교차로 위에서 `PROBE node` 의 `flags/class/street/links` 를 모아 고속도로·터널·신호 비트와 도로명 해시 대응(7-5)을 찾는다. 그전까지 커넥터는 경로의 고속도로/터널을 모르므로 경로 위 속도 제한은 시내(80 km/h)로만 판단하고, 고속도로 거리 단계는 쓰이지 않는다.
5. 경로를 따라가며 게임 기본 GPS 음성이 들리지 않는지(7-6 후반) 듣는다.
6. 요금소 통과 시 좌표(7-7). 단속 카메라는 GTA 6 에 없으므로(5장) 구현하지 않는다.
