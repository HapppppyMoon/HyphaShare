<div align="center">

<img src="docs/icon.png" width="120" alt="HyphaShare 아이콘">

# HyphaShare

**소프트웨어 KVM 스위치: 키보드·마우스·클립보드 하나로 여러 컴퓨터를 네트워크로 쓰기**

케이블도 스위치 장비도 필요 없습니다. 커서를 모니터 끝으로 밀면 그대로 옆 컴퓨터를 조작합니다.

[![build](https://github.com/HapppppyMoon/HyphaShare/actions/workflows/build.yml/badge.svg)](https://github.com/HapppppyMoon/HyphaShare/actions/workflows/build.yml)
![Ubuntu](https://img.shields.io/badge/Ubuntu-X11-E95420?logo=ubuntu&logoColor=white)
![Windows](https://img.shields.io/badge/Windows-x64%20%7C%20ARM64-0078D4?logo=windows&logoColor=white)
![macOS](https://img.shields.io/badge/macOS-11%2B-000000?logo=apple&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-2024-000000?logo=rust&logoColor=white)
![License](https://img.shields.io/badge/license-GPL--3.0-3bb273)

[English](README.md) · **한국어**

</div>

---

> 🍄 균사(hypha)는 곰팡이·버섯의 실입니다. 땅속에서 떨어져 있는 나무들을 서로 이어 양분을 주고받게 합니다.
> HyphaShare도 기기들을 이어서, 커서·키 입력·텍스트·이미지·파일이 한 대의 컴퓨터처럼 오가게 합니다.

<div align="center">
<img src="docs/layout.svg" width="720" alt="노트북 2는 모니터 2의 위쪽과 모니터 3의 왼쪽 어느 쪽으로든 넘어가고, 노트북 1은 모니터 2와 모니터 1의 아래에 있음">
</div>

## ✨ 왜 HyphaShare인가

Barrier나 Deskflow는 컴퓨터 한 대를 **사각형 하나로 보고 한쪽 면에만** 붙입니다. 실제 책상은 그렇게 생기지 않았습니다.

|  | Barrier / Deskflow | **HyphaShare** |
|---|---|---|
| 노트북을 둘 수 있는 곳 | 컴퓨터 전체의 한쪽 면 | **아무 모니터의 아무 가장자리** |
| 울트라와이드, 해상도가 다른 모니터 | 경계가 정확히 맞아야 함 | **상자 크기와 위치로 가장자리의 어디는 넘어가고 어디는 막을지 직접 정함** |
| PrtSc, 한/영, 한자 키 | OS가 다르면 자주 깨짐 | **키보드상 물리적 위치로 전달** |
| 클립보드 | 글자 깨짐, 이미지 안 됨 | **UTF-8 텍스트, PNG 이미지, 파일** |

## 🚀 기능

- 🖱️ **키보드·마우스**: 어느 기기에서든 다른 기기를 조작합니다. 휠과 측면 버튼도 지원합니다
- 🗺️ **모니터 단위 배치**: 모든 기기의 모니터를 끌어서 배치합니다. 커서는 상자가 맞닿은 부분으로만 넘어갑니다. 실제 책상 위 모니터와 같습니다
- 📋 **클립보드**: 텍스트, 이미지, 파일·폴더를 크기 제한 없이 평소처럼 복사·붙여넣기합니다. 파일은 파일 탐색기에 붙여넣을 때만 전송되고, 다른 곳에 붙여넣으면 파일 위치가 텍스트로 들어갑니다
- 🔐 **보안**: 6자리 코드로 한 번만 페어링하면 됩니다. 모든 연결은 Noise 프로토콜로 암호화됩니다
- 📡 **설정 없이 연결**: 같은 네트워크의 기기는 서로 자동으로 찾습니다.
- 🔀 **여러 기기 동시 연결**: PC 한 대를 여러 기기와 동시에 연결해 쓸 수 있습니다
- 🎚️ **배치대로 공유**: 배치 화면에서 다른 기기 상자에 붙어 있는 기기만 공유합니다. 노트북으로 발표 중이라면 그 상자를 떼어 놓으세요
- 💻 **듀얼 부팅**: 한 OS의 상자를 다른 OS 상자의 가운데에 끌어 놓으면, 한 노트북의 두 OS가 같은 자리를 씁니다
- 📜 **클립보드 기록**: Win+V(윈도우)나 Super+V(우분투)를 누르면 어느 기기에서 복사했든 검색해서 붙여넣을 수 있습니다. 창은 마우스 바로 옆에 뜨고, 이미지도 남습니다
- 🌐 **한국어·영어**: 화면 언어가 시스템 언어를 따라갑니다
- ⌨️ **키 매핑**: 기기마다 어떤 키를 어떤 키로 보낼지 바꿀 수 있습니다. 맥과 다른 OS 사이에서는 Command와 Ctrl이 알아서 맞춰지고, 맥의 Caps Lock으로 한/영을 바꿉니다
- 🔔 **새 버전 알림**: 켤 때와 6시간마다 GitHub에서 새 릴리스를 확인하고, 작은 창으로 알려 줍니다
- 🆓 **무료, 오픈소스** (GPL-3.0)

## 📦 설치

| 환경 | 설치 파일 |
|---|---|
| 🐧 우분투 (X11, x64) | [**hyphashare_amd64.deb**](https://github.com/HapppppyMoon/HyphaShare/releases/latest/download/hyphashare_amd64.deb) ("소프트웨어 설치"로 열거나 `sudo apt install ./hyphashare_amd64.deb`) |
| 🪟 윈도우 10/11 x64 | [**HyphaShare-Setup-x64.exe**](https://github.com/HapppppyMoon/HyphaShare/releases/latest/download/HyphaShare-Setup-x64.exe) |
| 🪟 윈도우 10/11 ARM64 | [**HyphaShare-Setup-arm64.exe**](https://github.com/HapppppyMoon/HyphaShare/releases/latest/download/HyphaShare-Setup-arm64.exe) |
| 🍎 macOS 11 이상 (Apple 실리콘·인텔) | [**HyphaShare-macOS.zip**](https://github.com/HapppppyMoon/HyphaShare/releases/latest/download/HyphaShare-macOS.zip) (압축을 풀고 HyphaShare를 응용 프로그램 폴더로 옮기세요) |

파일 이름을 누르면 최신 버전이 바로 받아집니다. 이전 버전은 [**Releases**](https://github.com/HapppppyMoon/HyphaShare/releases) 페이지에 있습니다.
모든 설치 파일은 로그인할 때 자동으로 실행되게 설정합니다. 윈도우용은 방화벽 규칙도 함께 추가합니다.

> [!NOTE]
> 설치 파일에 코드 서명이 없어서 윈도우와 맥이 실행 전에 경고할 수 있습니다.
> - **"Windows의 PC 보호"** 창(SmartScreen)이 뜨면 **추가 정보**를 누른 뒤 **실행**을 누르세요.
> - **브라우저가 다운로드를 막으면** 다운로드 목록에서 **유지**를 고르세요(Edge: **⋯ → 유지 → 자세히 표시 → 그래도 계속**).
> - **맥에서 "확인되지 않은 개발자"라며 열리지 않으면** HyphaShare를 우클릭하고 **열기**를 누르세요. 처음 실행하면 **시스템 설정 → 개인정보 보호 및 보안**에서 **손쉬운 사용**과 **입력 모니터링**에 HyphaShare를 켜고 다시 실행해야 합니다.
> - **스마트 앱 컨트롤이 실행 버튼 없이 막으면** 파일을 우클릭해 **속성**을 열고 **차단 해제**에 체크한 뒤 **확인**을 누르고 다시 실행하세요. 그래도 막히면 **Windows 보안 → 앱 및 브라우저 컨트롤**에서 스마트 앱 컨트롤을 꺼야 합니다.

## 🏁 빠른 시작

1. 모든 기기에서 HyphaShare를 실행하고, 트레이 아이콘 메뉴에서 **배치·연결 설정 열기**를 누릅니다
2. 배치 화면 왼쪽 위에 뜬 근처 기기를 모니터 옆에 끌어 놓고, 상대 기기 화면에 뜬 6자리 코드를 입력합니다
3. 모니터 상자를 끌어서 실제 책상 배치대로 놓습니다
4. 커서를 화면 밖으로 밀어 보세요 🎉

> [!WARNING]
> Barrier, ClipCascade 같은 프로그램은 먼저 종료하세요. 같은 입력과 클립보드를 잡으려고 서로 충돌합니다.

> [!TIP]
> 커서가 먹통이 되면 지금 쓰는 키보드에서 **Ctrl+Alt+Shift+Esc**(맥: Control+Option+Shift+Esc)를 누르세요. 커서가 돌아오고 모든 기기가 다시 연결됩니다. 키는 설정 화면에서 바꿀 수 있습니다.

## 🔗 Tailscale과 함께 쓰기

기기들이 같은 [Tailscale](https://tailscale.com) 네트워크에 있으면, 서로 다른 와이파이에 있어도 근처 기기로 자동으로 나타납니다. 주소를 입력할 필요 없이 같은 공유기에 있을 때처럼 끌어 놓아 연결하면 됩니다.

- 두 기기가 같은 공유기에도 함께 연결돼 있으면, 처음 연결할 때 공유기 쪽을 먼저 씁니다
- 따로 설정할 것은 없습니다. 기기에 Tailscale이 설치돼 있고 로그인돼 있기만 하면 됩니다

<sub>Tailscale은 Tailscale Inc.의 상표입니다. HyphaShare는 Tailscale과 관계없는 독립 프로젝트입니다.</sub>

## 🔒 윈도우 서비스 모드

윈도우는 보통 프로그램이 잠금 화면, UAC 확인 창, 관리자 권한으로 실행한 프로그램의 창을 조작하지 못하게 막습니다. 윈도우 설치 파일에서 **Run as a Windows service**에 체크하면 그런 화면에서도 커서와 키보드가 동작합니다.

- 이때 HyphaShare는 로그인 전, 윈도우가 켜질 때부터 실행됩니다. 그래서 다른 기기에서 이 PC의 잠금을 풀 수도 있습니다
- SYSTEM 계정으로 실행되기 때문에, 기존 연결 정보는 설치할 때 한 번 옮겨집니다. 트레이 메뉴에는 **로그인 시 자동 실행**과 **종료**가 없습니다
- 끄려면 체크를 해제하고 설치 파일을 다시 실행하세요

## 🛠️ 직접 빌드

```sh
cargo test
cargo deb                                       # 우분투 .deb
cargo check --target aarch64-pc-windows-msvc    # 리눅스에서 윈도우용 컴파일 검사
```

<details>
<summary><b>포트와 파일 위치</b></summary>

| | |
|---|---|
| TCP 47821 | 암호화된 연결 |
| UDP 47820 | 기기 찾기 신호 |
| 127.0.0.1:47822 | 설정 화면 (이 기기에서만 열리고, 토큰으로 보호됩니다) |
| 설정·키 | `~/.config/hyphashare/` · `%APPDATA%\hyphashare\` |
| 로그 | `~/.cache/hyphashare/log.txt` · `%LOCALAPPDATA%\hyphashare\log.txt` |

</details>

## 🗺️ 로드맵

- [x] 모니터 단위 경계, 키보드·마우스, 클립보드(텍스트·이미지·파일)
- [x] 우분투(X11), 윈도우 x64·ARM64
- [x] 다른 네트워크의 기기 연결 (Tailscale)
- [x] 윈도우 서비스 모드: 잠금 화면과 관리자 권한 창 조작
- [ ] macOS (테스트 중)
- [ ] Android
- [ ] Wayland

## 📄 라이선스

[GPL-3.0](LICENSE)
