; Instalador do Corrosion para Windows (Inno Setup 6).
; Compilar: iscc /DAppVersion=0.11.0 installer\corrosion.iss
; Espera em dist\ os dois .exe gerados pelo CI.
;
; Instala só para o usuário (sem pedir administrador), em
; %LOCALAPPDATA%\Programs\Corrosion: assim a atualização dentro do app
; consegue trocar o executável sozinha.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{7C2E5A1D-3B8F-4E6A-9D41-C0A5B7E2F913}
AppName=Corrosion
AppVersion={#AppVersion}
AppVerName=Corrosion {#AppVersion}
AppPublisher=Gustavo Verneck
AppPublisherURL=https://github.com/gustavoverneck/corrosion
AppSupportURL=https://github.com/gustavoverneck/corrosion/issues
AppUpdatesURL=https://github.com/gustavoverneck/corrosion/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\Corrosion
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=corrosion-windows-setup
SetupIconFile=..\assets\icon\corrosion.ico
UninstallDisplayIcon={app}\Corrosion.exe
UninstallDisplayName=Corrosion
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Fecha o Corrosion aberto antes de trocar o executável.
CloseApplications=force
RestartApplications=no

[Languages]
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
pt.TypeWasapi=Padrão: WASAPI (recomendado)
en.TypeWasapi=Standard: WASAPI (recommended)
pt.TypeAsio=Com drivers ASIO (placas de som com driver ASIO)
en.TypeAsio=With ASIO drivers (audio interfaces with an ASIO driver)
pt.CompWasapi=Corrosion (WASAPI)
en.CompWasapi=Corrosion (WASAPI)
pt.CompAsio=Corrosion com ASIO
en.CompAsio=Corrosion with ASIO

[Types]
Name: "wasapi"; Description: "{cm:TypeWasapi}"
Name: "asio"; Description: "{cm:TypeAsio}"

[Components]
Name: "wasapi"; Description: "{cm:CompWasapi}"; Types: wasapi; Flags: exclusive
Name: "asio"; Description: "{cm:CompAsio}"; Types: asio; Flags: exclusive

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\dist\corrosion-windows-wasapi.exe"; DestDir: "{app}"; DestName: "Corrosion.exe"; Components: wasapi; Flags: ignoreversion
Source: "..\dist\corrosion-windows-asio.exe"; DestDir: "{app}"; DestName: "Corrosion.exe"; Components: asio; Flags: ignoreversion
Source: "..\presets\*.json"; DestDir: "{app}\presets"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Corrosion"; Filename: "{app}\Corrosion.exe"
Name: "{autodesktop}\Corrosion"; Filename: "{app}\Corrosion.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Corrosion.exe"; Description: "{cm:LaunchProgram,Corrosion}"; Flags: nowait postinstall skipifsilent

; As configurações e os presets do usuário (em AppData e Documentos) ficam
; ao desinstalar: reinstalar não perde nada.
