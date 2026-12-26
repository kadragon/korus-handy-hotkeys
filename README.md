# KORUS Handy Hotkeys

Windows에서 HANDYGroupware8 전자결재 문서를 다룰 때 도구 모음 버튼을 키보드로 누를 수 있는 트레이 앱입니다.

## 설치와 사용

Windows x64용 설치 파일이 [GitHub Releases](https://github.com/kadragon/korus-handy-hotkeys/releases)에 올라오면 `KorusHandyHotkeys-Setup-x64.exe`를 내려받아 설치하세요. 현재 사용자 계정에 설치되며 시작 메뉴에서 `KorusHandyHotkeys`를 실행할 수 있습니다. 설치 파일이 없으면 아래 소스 실행 방법을 따르세요.

1. HANDY 문서 창을 맨 앞으로 가져오세요.
2. **Alt+I**를 누르면 ‘문서정보·결재선·수신자 지정’ 또는 ‘결재정보’가 열립니다. 처음에는 이 단축키만 켜져 있습니다.
3. 단축키가 기억나지 않으면 **Alt**만 눌렀다 떼세요. 버튼 위에 표시된 영문자를 누르면 실행되고 **Esc**를 누르면 안내가 사라집니다.

현재 문서 창(`XSAppr.exe`)에서 사용할 수 있는 버튼을 하나로 특정할 수 있을 때만 실행합니다. **승인, 반려, 회수 등은 즉시 처리될 수 있으니** 단축키를 지정할 때 주의하세요.

## 단축키 설정

트레이 메뉴에서 ‘단축키 설정’을 열고 기능별로 **Alt + 영문자**를 지정한 뒤 ‘적용’을 누르세요. 설정은 `%LOCALAPPDATA%\KorusHandyHotkeys\shortcuts.toml`에 저장됩니다. ‘내보내기’로 백업하고 ‘가져오기’로 변경 내용을 확인한 뒤 적용할 수 있습니다.

트레이 메뉴에서 ‘현재 단축키’를 확인하거나 ‘일시 중지’, ‘로그인할 때 자동 실행’을 선택할 수 있습니다. 설치판에서 업데이트를 내려받아 검증을 마치면 트레이 메뉴에서 ‘종료’를 선택할 때 설치합니다.

## 소스에서 실행하고 테스트하기

Windows x64에서 Rust stable(MSVC), Visual Studio Build Tools의 C++ 빌드 도구와 Windows SDK를 설치하세요. 저장소 루트에서 다음 명령으로 실행합니다.

```powershell
cargo +stable run --locked
```

트레이에서 앱을 종료한 뒤 CI와 같은 검사를 실행하려면 rustfmt와 Clippy가 필요합니다.

```powershell
cargo +stable fmt --check
cargo +stable clippy --locked --all-targets -- -D warnings
cargo +stable test --locked
```

[키보드 입력](src/keyboard.rs)과 [문서 창 및 버튼 탐색](src/windows.rs), [트레이 메뉴](src/tray.rs), [설정 화면](src/settings.rs)은 `src/`에 있습니다. 설치 파일은 [PowerShell 스크립트](scripts/package-windows.ps1)와 [NSIS 스크립트](installer/handy-hotkeys.nsi)로 만듭니다.

## 배포

로컬 빌드에서 공개 키를 설정하지 않으면 자동 업데이트가 꺼집니다. 배포할 때는 GitHub Actions 변수에 `KORUS_UPDATE_PUBLIC_KEY`를, 비밀 값에 `KORUS_UPDATE_SIGNING_KEY`를 등록하세요. [Cargo.toml](Cargo.toml)의 버전 앞에 `v`를 붙인 태그를 푸시하면 [배포 워크플로](.github/workflows/release.yml)가 설치 파일과 서명된 업데이트 정보를 게시합니다. 자세한 절차는 [배포 안내](docs/release.md)를 참고하세요.
