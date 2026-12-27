# Cài cuagear: tải cuagear.exe bản mới nhất từ GitHub Releases rồi chạy `cuagear install`.
#   irm https://raw.githubusercontent.com/truongletann/cuagear/main/scripts/install.ps1 | iex
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$url = 'https://github.com/truongletann/cuagear/releases/latest/download/cuagear.exe'
$tmp = Join-Path $env:TEMP ("cuagear-setup-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$exe = Join-Path $tmp 'cuagear.exe'

Write-Host "Đang tải $url ..."
Invoke-WebRequest -Uri $url -OutFile $exe -UseBasicParsing
Unblock-File $exe

Write-Host "Đang cài cuagear vào %LOCALAPPDATA%\Programs\cuagear ..."
# cuagear.exe là app GUI: phải chờ bằng Start-Process -Wait mới lấy được mã thoát.
$p = Start-Process -FilePath $exe -ArgumentList 'install' -Wait -PassThru -NoNewWindow
$code = $p.ExitCode
Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue

if ($code -eq 0) {
    Write-Host "Xong! Icon pin cuagear đã hiện trên khay hệ thống và tự chạy cùng Windows." -ForegroundColor Green
    Write-Host "Mở cửa sổ PowerShell mới để dùng lệnh 'cuagear' (vd. cuagear probe, cuagear uninstall --all)."
} else {
    # Không dùng 'exit': script chạy qua 'irm | iex' sẽ đóng luôn cửa sổ PowerShell.
    Write-Host "Cài đặt thất bại (mã $code)." -ForegroundColor Red
}
