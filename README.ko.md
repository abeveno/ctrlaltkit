<p align="center"><img src="assets/logo.png" width="420" alt="Ctrl-Alt-Kit"></p>

# Ctrl-Alt-Kit

[English](README.md) · [Tiếng Việt](README.vi.md) · [Bahasa Indonesia](README.id.md) · [Português](README.pt-BR.md) · [日本語](README.ja.md) · **한국어** · [简体中文](README.zh-Hans.md) · [繁體中文](README.zh-Hant.md)

Windows 탐색기의 오른쪽 클릭 메뉴에서 파일을 변환하고 화면을 캡처하고 녹화하는 무료 도구입니다. Rust로 작성된 오픈 소스 프로그램입니다.

모든 작업은 내 컴퓨터에서 이루어집니다. "Google Drive" 도구 외에는 파일을 밖으로 보내지 않습니다. 앱은 하루에 한 번까지만 github.com에 새 버전이 있는지 확인합니다([개인정보 안내](PRIVACY.md), 영어).

0.21부터 텍스트·코드 편집기, 앱 제거 도구, OpenVPN·WireGuard·Surfshark를 지원하는 VPN도 있습니다.

![Ctrl-Alt-Kit](docs/images/command.gif)

| | |
|---|---|
| ![거의 모든 파일 보기](docs/images/viewer.png) | ![두 창 파일 관리자](docs/images/files.png) |
| 거의 모든 파일 보기 | 두 창 파일 관리자 |
| ![모든 도구를 한 창에서](docs/images/home.ko.png) | ![스스로 일하는 폴더](docs/images/watch.png) |
| 모든 도구를 한 창에서 | 스스로 일하는 폴더 |

## 설치

| 파일 | 용도 |
|---|---|
| `CtrlAltKit-<버전>-setup.exe` | 현재 사용자용. 관리자 권한이 필요 없습니다. 오른쪽 클릭 메뉴를 켭니다 |
| `CtrlAltKit-<버전>-portable.zip` | 압축을 풀고 바로 실행. 설정은 같은 폴더에 저장됩니다 |

[릴리스 페이지](https://github.com/abeveno/ctrlaltkit/releases)에서 내려받으십시오. 64비트 Windows 10 또는 11이 필요합니다. 아직 코드 서명이 없어 SmartScreen 경고가 나올 수 있습니다.
표시 언어는 Windows를 따르며, 설정 > 응용 프로그램 > 언어에서 바꿀 수 있습니다.

## 한국어 사용자를 위해

- **한국어 AI 음성**([Supertonic 3](https://huggingface.co/supertone-oss-archive/supertonic-3), 10가지 목소리)으로 오디오북과 더빙을 만듭니다.
- **한국어 받아쓰기와 자막**([tinyasr](https://github.com/dkaraush/tinyasr), 약 40MB).
- **한국어 문자 인식(OCR)**. Windows에 한국어 문자 인식이 있으면 그것을 먼저 씁니다.
- **카카오톡으로 보내기**: 파일을 복사하고 카카오톡을 엽니다. 대화를 고르고 Ctrl+V를 누르십시오.
- **명령 상자가 한국어를 알아듣습니다**: "배경 제거", "압축 풀기", "일본어로 번역"처럼 입력하면 됩니다.
- 오래된 EUC-KR 텍스트와 ZIP 파일 이름도 올바르게 읽습니다.
- 내 언어에 맞는 AI 모델만 보여 줍니다.

## 할 수 있는 일

| 오른쪽 클릭 | 도구 |
|---|---|
| 사진 | 변환, 배경 제거\*, 확대\*, 물체 지우기\*, 1:1, 4:5, 9:16, 16:9 자르기, 로고 넣기, 원하는 용량으로 압축, 글자 복사(OCR), EXIF와 GPS 제거 |
| 동영상 | 변환, 소리 추출(MP3), 자막\*, 자막 번역\*, 더빙\*, 보컬 분리\*, 무음 제거, 세로 영상으로 변환, 원하는 용량으로 압축 |
| 오디오 | 변환, 받아쓰기\*, 잡음 제거, 음량 맞추기 |
| PDF, Word | 합치기, 나누기, 압축, OCR, 소리 내어 읽기, 오디오북\* |
| Excel, CSV | CSV 보기와 편집, 합치기, 중복 행 제거, 열로 나누기, 빠른 차트 |
| 서버 | 파일 관리자의 FTP와 SFTP, PuTTY 방식의 SSH 터미널. 계정은 암호화하여 저장 |
| 삭제한 파일 | NTFS, FAT, exFAT 드라이브와 메모리 카드에서 복구(Windows) |
| 압축 파일 | ZIP, RAR, 7Z, TAR, ISO 등 풀기(암호 포함) |
| 폴더 | 중복 파일 찾기, 공간 확인, 파일 정리 |

약 340가지 파일을 여는 뷰어, 두 창 파일 관리자, 재압축 없는 동영상 자르기, 레시피(여러 도구를 차례로 실행), 폴더 감시도 있습니다.

## AI 모델

\* 표시가 있는 도구는 내 컴퓨터에서 실행되는 AI 모델을 씁니다. 설치 파일에는 들어 있지 않으며, 설정 > 구성 요소에서 내려받고 삭제합니다.
번역에는 [Hy-MT3](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF)를 씁니다. 본인의 허락 없이 AI 음성으로 다른 사람을 흉내 내지 마십시오.

## 명령 상자

탐색기에서 파일을 고르고 `Ctrl + Alt + K`를 누른 다음 하고 싶은 일을 입력하십시오. 숨은 도구 모음이 켜져 있을 때 이 단축키를 쓸 수 있습니다.

## 키보드, 절전 방지, 이름 바꾸기

- **입력기**(설정 > 입력기): 두벌식 한글을 모든 프로그램에서 입력합니다. 오른쪽 Alt로 켜고 끕니다. 베트남어, 일본어, 중국어, 포르투갈어 악센트도 지원하며, 일본어와 중국어는 사전을 따로 내려받습니다.
- **키보드**(설정 > 키보드): 키의 기능을 바꾸거나 단축키에 작업을 지정합니다. 글 입력, 프로그램이나 웹 페이지 열기, Ctrl-Alt-Kit 기능 실행이 가능합니다. PowerToys의 설정도 가져올 수 있습니다.
- **절전 방지**(설정 > 절전 방지): 고른 시간 동안 컴퓨터가 절전 모드로 들어가지 않습니다.
- **파일 이름 일괄 변경**: 오른쪽 클릭으로 열고, 바꾸기 전에 새 이름을 모두 확인하며, 되돌릴 수도 있습니다.

## 화면 캡처와 녹화

포인터를 화면 맨 위에 대면 숨은 도구 모음이 나타납니다. `PrtSc`는 전체 화면, `Ctrl + PrtSc`는 영역, `Ctrl + Alt + PrtSc`는 스크롤 창을 캡처하고, `Ctrl + Shift + PrtSc`는 화면을 녹화합니다.

## 더 알아보기

자세한 설명, 명령줄, 빌드 방법은 [영어 README](README.md)에 있습니다. 바뀐 점은 [변경 기록](CHANGELOG.md)을 보십시오. 번역은 `crates/fc-model/lang/ko.po`에 있으며 수정 제안을 환영합니다. 라이선스: GPL v3.
