; cash's per-user installer: Inno Setup 6, no admin, the same release files the zip
; carries, in Scoop's layout so an upgrade never overwrites a running cash.exe.
;
;   iscc /DAppVersion=1.5.0 /DSourceDir=..\..\dist packaging\inno\cash.iss
;
; SourceDir holds what the release zip holds: cash.exe, README.md, LICENSE, NOTICE,
; licenses\ and THIRD-PARTY-LICENSES.html. The files go to
; %LOCALAPPDATA%\Programs\cash\<version>\; `cash --install-finish` then points the
; `current` junction at that directory, puts it on the user PATH, writes the Windows Terminal
; profile, makes the tool links when asked, writes the starter ~/.bashrc once, and sweeps
; old version directories nothing runs. Every step after the copy is cash's own command, so
; the Scoop channel and this one share one implementation.
;
; Silent: cash-vX.Y.Z-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
;         [/DIR="C:\path"] [/TASKS="links,explorer,sh,claude,scoop" | /TASKS=""] [/LOG="file"]

#ifndef AppVersion
  #error Pass /DAppVersion=X.Y.Z
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist"
#endif

[Setup]
AppId={{B7E3A0C4-5D2F-4F4B-9E8A-7C1D2B3E4F50}
AppName=cash
AppVersion={#AppVersion}
AppVerName=cash {#AppVersion}
AppPublisher=Tom Cool
AppPublisherURL=https://github.com/tomcoolpxl/cash
AppSupportURL=https://github.com/tomcoolpxl/cash/issues
AppUpdatesURL=https://github.com/tomcoolpxl/cash/releases
VersionInfoVersion={#AppVersion}
VersionInfoDescription=cash, one binary with Bash 5.3 and the Unix tools built in, native on Windows
DefaultDirName={localappdata}\Programs\cash
DisableDirPage=auto
DisableProgramGroupPage=yes
DisableReadyPage=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
LicenseFile={#SourceDir}\LICENSE
SetupIconFile=..\..\assets\cash.ico
UninstallDisplayIcon={app}\current\cash.exe
UninstallDisplayName=cash
OutputDir=..\..\target\installer
OutputBaseFilename=cash-v{#AppVersion}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; A running cash.exe is never touched: the files go to a new version directory and the
; junction moves, so nothing has to be closed, and a shell must not be sent Ctrl-C.
CloseApplications=no
RestartApplications=no
ChangesEnvironment=yes
; Upgrades and uninstalls are per user, under HKCU.
UsePreviousAppDir=yes
UsePreviousTasks=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "links"; Description: "Make the tools programs on PATH (ls.exe, sed.exe, awk.exe, ...), for editors, make and scripts outside cash"; GroupDescription: "Tools:"
Name: "scoop"; Description: "Also install Scoop, a package manager for command-line tools (runs Scoop's own installer)"; GroupDescription: "Tools:"; Flags: unchecked
Name: "explorer"; Description: "Add ""Open cash here"" to Explorer's menu of a directory"; GroupDescription: "Explorer:"
Name: "sh"; Description: "Open .sh scripts with cash (where Git Bash has them, cash joins ""Open with"")"; GroupDescription: "Explorer:"
; Unchecked here; the Select Tasks page ticks it when Claude Code is on the machine
; (HasClaudeCode in [Code]), since a flag cannot vary at run time.
Name: "claude"; Description: "Use cash as Claude Code's Bash (sets CLAUDE_CODE_GIT_BASH_PATH in its settings.json)"; GroupDescription: "AI agents:"; Flags: unchecked

[Icons]
; The Start menu's cash: Windows Terminal with cash's profile, or cash in a console
; window on a Windows without Terminal (D85). Removed with the rest on uninstall.
Name: "{userprograms}\cash"; Filename: "{code:TerminalExe}"; Parameters: "-p cash"; IconFilename: "{app}\current\cash.exe"; Comment: "cash in Windows Terminal"; Check: HasTerminal
Name: "{userprograms}\cash"; Filename: "{app}\current\cash.exe"; WorkingDir: "{%USERPROFILE}"; Comment: "cash"; Check: not HasTerminal

[Files]
Source: "{#SourceDir}\cash.exe"; DestDir: "{app}\{#AppVersion}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}\{#AppVersion}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}\{#AppVersion}"; Flags: ignoreversion
Source: "{#SourceDir}\NOTICE"; DestDir: "{app}\{#AppVersion}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD-PARTY-LICENSES.html"; DestDir: "{app}\{#AppVersion}"; Flags: ignoreversion
Source: "{#SourceDir}\licenses\*"; DestDir: "{app}\{#AppVersion}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs

[Run]
; The junction, PATH, the Terminal profile, the links (task), the starter bashrc, the
; sweep of old versions; with the scoop task, Scoop's installer last. Hidden: it prints
; one line per step, which /LOG keeps.
Filename: "{app}\{#AppVersion}\cash.exe"; Parameters: "--install-finish ""{app}"" --links"; Tasks: links; Flags: runhidden waituntilterminated; StatusMsg: "Finishing the install..."
Filename: "{app}\{#AppVersion}\cash.exe"; Parameters: "--install-finish ""{app}"""; Tasks: not links; Flags: runhidden waituntilterminated; StatusMsg: "Finishing the install..."
Filename: "{app}\{#AppVersion}\cash.exe"; Parameters: "--install-finish ""{app}"" --scoop"; Tasks: scoop; Flags: waituntilterminated; StatusMsg: "Installing Scoop..."
; "Open cash here" in Explorer (D85), through `current`, which the finish has just made;
; an unchecked task takes an earlier one away.
Filename: "{app}\current\cash.exe"; Parameters: "--explorer-menu"; Tasks: explorer; Flags: runhidden waituntilterminated; StatusMsg: "Adding ""Open cash here"" to Explorer..."
Filename: "{app}\current\cash.exe"; Parameters: "--remove-explorer-menu"; Tasks: not explorer; Flags: runhidden waituntilterminated
; .sh scripts (D87), the same way.
Filename: "{app}\current\cash.exe"; Parameters: "--associate-sh"; Tasks: sh; Flags: runhidden waituntilterminated; StatusMsg: "Opening .sh scripts with cash..."
Filename: "{app}\current\cash.exe"; Parameters: "--remove-sh-association"; Tasks: not sh; Flags: runhidden waituntilterminated
; Claude Code's settings.json, through `current`; an unchecked task runs nothing, so a user
; who unticks it keeps what they have. A silent install (winget's /TASKS has `claude`) acts
; only when cash finds Claude Code on the machine.
Filename: "{app}\current\cash.exe"; Parameters: "--claude-code"; Tasks: claude; Check: not WizardSilent; Flags: runhidden waituntilterminated; StatusMsg: "Pointing Claude Code at cash..."
Filename: "{app}\current\cash.exe"; Parameters: "--claude-code --if-installed"; Tasks: claude; Check: WizardSilent; Flags: runhidden waituntilterminated; StatusMsg: "Pointing Claude Code at cash..."
Filename: "{app}\{#AppVersion}\cash.exe"; Description: "Open cash"; Flags: postinstall nowait skipifsilent

[UninstallRun]
; Before the files go: the links and their PATH entry, current's PATH entry, the Terminal
; profile, the junction. ~/.bashrc, history and config stay. The uninstaller runs with
; Windows' redirection-trust mitigation, which its children inherit, so nothing it starts
; may cross the `current` junction ("the path cannot be traversed because it contains an
; untrusted mount point"); RemoverExe finds a cash.exe in a version directory directly,
; whichever version `cash --update` has left there.
Filename: "{code:RemoverExe}"; Parameters: "--install-remove ""{app}"""; Flags: runhidden waituntilterminated; RunOnceId: "remove"

[UninstallDelete]
Type: filesandordirs; Name: "{app}\bin"
Type: filesandordirs; Name: "{app}"

[Code]
// A cash.exe in a version directory under {app}, for the uninstaller: not through the
// `current` junction, which the uninstaller's processes may not cross. Any version
// serves for --install-remove; the newest-named directory is preferred.
function RemoverExe(Param: String): String;
var
  App, Found: String;
  Rec: TFindRec;
begin
  App := ExpandConstant('{app}');
  Found := '';
  if FindFirst(App + '\*', Rec) then
  begin
    try
      repeat
        if (Rec.Attributes and FILE_ATTRIBUTE_DIRECTORY <> 0) and
           (Rec.Attributes and FILE_ATTRIBUTE_REPARSE_POINT = 0) and
           (Rec.Name <> '.') and (Rec.Name <> '..') and (Rec.Name <> 'bin') and
           FileExists(App + '\' + Rec.Name + '\cash.exe') then
          if (Found = '') or (CompareText(Rec.Name, Found) > 0) then
            Found := Rec.Name;
      until not FindNext(Rec);
    finally
      FindClose(Rec);
    end;
  end;
  if Found = '' then
  begin
    Log('No version directory with cash.exe under ' + App + '; nothing to run');
    Result := App + '\current\cash.exe';
  end
  else
    Result := App + '\' + Found + '\cash.exe';
  Log('Remover: ' + Result);
end;

// Windows Terminal's wt.exe, the alias the inbox and the Store's Terminal put in the
// user's WindowsApps, for the Start menu's shortcut.
function TerminalExe(Param: String): String;
begin
  Result := ExpandConstant('{localappdata}\Microsoft\WindowsApps\wt.exe');
end;

function HasTerminal(): Boolean;
begin
  Result := FileExists(TerminalExe(''));
end;

// Claude Code is on the machine: its settings directory, `claude` on PATH, or the native
// install's claude.exe. The desktop app and the VS Code extension make ~/.claude.
function HasClaudeCode(): Boolean;
var
  Profile: String;
begin
  Profile := ExpandConstant('{%USERPROFILE}');
  Result := DirExists(Profile + '\.claude') or
            (FileSearch('claude.exe', GetEnv('PATH')) <> '') or
            (FileSearch('claude.cmd', GetEnv('PATH')) <> '') or
            FileExists(Profile + '\.local\bin\claude.exe');
end;

// The claude task is ticked once, when the Select Tasks page first shows, if Claude Code
// is there and no earlier install offered the task: then UsePreviousTasks has restored
// the user's own choice, ticked or not, and that stands. A silent install takes /TASKS.
var
  ClaudeTicked: Boolean;

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpSelectTasks) and not ClaudeTicked then
  begin
    ClaudeTicked := True;
    if (GetPreviousData('ClaudeTask', '') = '') and HasClaudeCode() then
    begin
      WizardSelectTasks('claude');
      Log('Claude Code found: the claude task is ticked');
    end;
  end;
end;

// Marks that this install offered the claude task, for the next one's CurPageChanged.
procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, 'ClaudeTask', 'offered');
end;

// A cash that Scoop installed is Scoop's to upgrade: refuse, pointing there.
function InitializeSetup(): Boolean;
var
  Scoop: String;
begin
  Result := True;
  Scoop := ExpandConstant('{%USERPROFILE}\scoop\apps\cash\current\cash.exe');
  if FileExists(Scoop) then
  begin
    if not WizardSilent() then
      MsgBox('cash is installed by Scoop on this account.' + #13#10 + #13#10 +
             'Upgrade it with:  scoop update cash' + #13#10 +
             'or remove it first with:  scoop uninstall cash', mbInformation, MB_OK);
    Log('Refused: a Scoop-installed cash at ' + Scoop);
    Result := False;
  end;
end;
