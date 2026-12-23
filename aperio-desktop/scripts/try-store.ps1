# Installs a package made for the Microsoft Store and uses the app in it against
# a server on this computer: it starts, shares a folder, takes a link of the
# dashboard, starts with the computer when asked to, and goes without a trace.
#
# For a computer that is thrown away afterwards. The Store has not signed the
# package yet, so this has Windows trust a certificate of its own, and it needs
# an administrator.
#
#   scripts/try-store.ps1 -Package <.msix> -Server <aperio-server.exe> -Pictures <folder>
param(
  [Parameter(Mandatory)] [string] $Package,
  [Parameter(Mandatory)] [string] $Server,
  [Parameter(Mandatory)] [string] $Pictures
)
$ErrorActionPreference = 'Stop'
$port = 18080
$debug = 19333
$token = 'trial-token-0123456789abcdef'
$work = Join-Path $env:TEMP "aperio-store-trial-$PID"
$home_ = Join-Path $env:USERPROFILE '.aperio\desktop'
New-Item -ItemType Directory -Force $Pictures, "$work\server", "$work\site", $home_ | Out-Null

function Say($what) { Write-Host "`n== $what" }

function Save-Screen($name) {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds
  $image = New-Object Drawing.Bitmap $screen.Width, $screen.Height
  [Drawing.Graphics]::FromImage($image).CopyFromScreen($screen.Location, [Drawing.Point]::Empty, $screen.Size)
  $image.Save((Join-Path (Resolve-Path $Pictures) "$name.png"))
}

function Wait-For($what, [scriptblock] $check) {
  foreach ($try in 1..80) {
    if (& $check) { Write-Host "ok: $what"; return }
    Start-Sleep -Milliseconds 500
  }
  try { Save-Screen 'failed' } catch {}
  Get-Content "$home_\*.log" -Tail 40 -ErrorAction SilentlyContinue
  throw "it does not happen: $what"
}

function Test-Shared {
  (curl.exe -s -m 2 -H 'Host: store.lab.test' "http://127.0.0.1:$port/") -eq 'from the store'
}

# The page of the app, asked and used through the browser that shows it.
function Use-Page($what) {
  node (Join-Path $PSScriptRoot 'try-store.mjs') $debug $what (Resolve-Path $Pictures)
  if ($LASTEXITCODE) { Save-Screen "failed-$what"; throw "the page: $what" }
}

Say 'Signing it, for this computer alone'
$sdk = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\10.*\x64\signtool.exe' | Sort-Object FullName | Select-Object -Last 1
$publisher = 'CN=E249E698-E912-45E8-A22C-A115376FD3A7'
$certificate = New-SelfSignedCertificate -Type Custom -Subject $publisher -KeyUsage DigitalSignature `
  -CertStoreLocation Cert:\CurrentUser\My -TextExtension '2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}'
Export-Certificate $certificate "$work\trial.cer" | Out-Null
Import-Certificate "$work\trial.cer" -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
$signed = Join-Path $work (Split-Path $Package -Leaf)
Copy-Item $Package $signed
& $sdk.FullName sign /fd SHA256 /sha1 $certificate.Thumbprint $signed
if ($LASTEXITCODE) { throw 'it cannot be signed' }

Say 'Installing it'
# The browser in the app, opened up for this. Only an administrator can.
$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments'
New-Item $policy -Force | Out-Null
New-ItemProperty $policy -Name 'aperio-desktop.exe' -Value "--remote-debugging-port=$debug" -Force | Out-Null
Add-AppxPackage $signed
$installed = Get-AppxPackage co3moz.Aperio
$installed | Format-List Name, Version, PackageFamilyName, InstallLocation
$app = "shell:AppsFolder\$($installed.PackageFamilyName)!Aperio"

Say 'A server, and something to share'
Set-Content "$work\site\index.html" 'from the store' -NoNewline
Set-Content "$work\init.json" '{"settings": {"access": "public"}}'
$env:PORT = $port; $env:APERIO_SERVER_TOKEN = $token; $env:APERIO_DATA_DIR = "$work\server"; $env:APERIO_INIT_FILE = "$work\init.json"
$running = Start-Process $Server -PassThru -WindowStyle Hidden -RedirectStandardOutput "$work\server.log" -RedirectStandardError "$work\server.err"
Wait-For 'the server answers' { (curl.exe -s -o NUL -w '%{http_code}' "http://127.0.0.1:$port/aperio/health") -eq '200' }
@{ accounts = @(@{
      id = "127_0_0_1_$port"
      server = @{ url = "http://127.0.0.1:$port"; token = $token }
      services = @(@{
          id = 'site'; title = 'My folder'; hostname = 'store.lab.test'; on = $true
          source = @{ kind = 'folder'; path = "$work\site" }; visitors = @{ who = 'everyone' }
        })
    }) } | ConvertTo-Json -Depth 9 | Out-File "$home_\settings.json" -Encoding ascii

Say 'Starting it from the Start menu'
Start-Process $app
Wait-For 'the folder is shared' { Test-Shared }
Use-Page 'about'
Save-Screen '1-window'

Say 'A link of the dashboard'
Start-Process "aperio://connect?server=http%3A%2F%2F127.0.0.1%3A$port&token=$token"
Use-Page 'link'
Save-Screen '2-link'

Say 'Starting with the computer, and a notification'
Use-Page 'autostart'
$state = "HKCU:\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData\$($installed.PackageFamilyName)\aperio"
if ((Get-ItemProperty $state).State -ne 2) { throw 'Windows does not start it with the computer' }
Write-Host 'ok: Windows starts it with the computer'
# Its window out of sight, for it says nothing to somebody who is looking.
Add-Type -Namespace Trial -Name Window -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int how);'
$minimize = 6
[Trial.Window]::ShowWindow((Get-Process aperio-desktop).MainWindowHandle, $minimize) | Out-Null
Start-Sleep 1
Use-Page 'notify'
Start-Sleep 2
Save-Screen '3-notification'
if (Select-String -Path "$home_\*.log" -Pattern 'a notification was not shown') { throw 'the notification was not shown' }
Write-Host 'ok: Windows took the notification'

Say 'Removing it'
Get-Process aperio-desktop | Stop-Process
Wait-For 'its clients are gone' { -not (Get-Process aperio-client -ErrorAction SilentlyContinue) }
Remove-AppxPackage $installed.PackageFullName
if (Get-AppxPackage co3moz.Aperio) { throw 'it is still there' }
Stop-Process $running

Say 'It works'
