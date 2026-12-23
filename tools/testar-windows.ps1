# Instala o NEXUS num Windows de verdade e confere: Defender, metadados, captura e queda do processo de transmissão.
# Uso: tools/testar-windows.ps1 dist/NEXUS-Windows.exe   (roda no CI; não mexe em nenhuma opção do Defender)
param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = 'Stop'
$out = New-Item -ItemType Directory -Force teste
$sum = Join-Path $out resumo.txt
function Say($t) { $t | Tee-Object -FilePath $sum -Append }
$exe = "$env:LOCALAPPDATA\Programs\NEXUS\nexus.exe"
$env:NEXUS_DIR = Join-Path $out dados
$failed = $false

# O programa não tem console: a saída vai para um arquivo.
function Run($name, $arguments, $seconds) {
    $p = Start-Process $exe $arguments -PassThru -RedirectStandardOutput "$out\$name.txt" -RedirectStandardError "$out\$name.erros.txt"
    $null = $p.Handle # sem isto o PowerShell perde o código de saída
    if (-not $p.WaitForExit($seconds * 1000)) { $p.Kill($true); return 'tempo esgotado' }
    $p.ExitCode
}

Say "Windows: $((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version)"
# Só o instalador: `-Wait` esperaria também o app que ele abre no fim.
$i = Start-Process (Resolve-Path $Installer) '/S /UPDATE' -PassThru
if (-not $i.WaitForExit(60000)) { throw 'O instalador não terminou.' }
Start-Sleep 3
Get-Process nexus -ErrorAction SilentlyContinue | Stop-Process -Force
Say "SHA-256 instalador: $((Get-FileHash $Installer).Hash)"
Say "SHA-256 nexus.exe:  $((Get-FileHash $exe).Hash)"
$v = (Get-Item $exe).VersionInfo
Say "Metadados: $($v.CompanyName) | $($v.ProductName) | $($v.FileDescription) | $($v.FileVersion) | $($v.LegalCopyright)"
if (-not ($v.CompanyName -and $v.FileVersion -and $v.LegalCopyright)) { $failed = $true; Say 'FALTAM METADADOS' }

$mp = "$env:ProgramFiles\Windows Defender\MpCmdRun.exe"
$s = Get-MpComputerStatus -ErrorAction SilentlyContinue
Say "Defender: serviço $($s.AMServiceEnabled), tempo real $($s.RealTimeProtectionEnabled), assinaturas $($s.AntivirusSignatureVersion)"
# As versões publicadas também: uma atualização do Defender pode passar a acusar um arquivo antigo.
$files = @((Resolve-Path $Installer).Path, $exe)
try {
    $published = Invoke-RestMethod 'https://api.github.com/repos/EliaxZen/nexus/releases?per_page=5'
    foreach ($r in $published) {
        $f = Join-Path $env:RUNNER_TEMP "publicado-$($r.tag_name).exe"
        Invoke-WebRequest ($r.assets | Where-Object name -EQ 'NEXUS-Windows.exe').browser_download_url -OutFile $f
        $files += $f
    }
} catch { Say "Não baixei as versões publicadas: $_" }
foreach ($f in $files) {
    $r = & $mp -Scan -ScanType 3 -File $f -DisableRemediation 2>&1 | Out-String
    Say "Defender em $(Split-Path $f -Leaf): código $LASTEXITCODE. $($r.Trim() -replace '\s+', ' ')"
    if ($LASTEXITCODE -eq 2 -and $r -match 'found [1-9]|Threat') { Write-Output "::warning::O Defender acusou $(Split-Path $f -Leaf)" }
}

$code = Run transmissao '--testar-transmissao' 240
Say "`nTeste de transmissão: código $code"
Say (Get-Content "$out\transmissao.txt" -Raw)
Say (Get-Content "$out\transmissao.erros.txt" -Raw)
if ("$code" -ne '0') { $failed = $true }

# Um "driver" que derruba o processo não pode derrubar o app: ele precisa terminar o teste e contar.
$env:NEXUS_QUEDA = 'quadro:libx264'
$code = Run queda '--testar-transmissao' 240
$env:NEXUS_QUEDA = $null
$t = Get-Content "$out\queda.txt" -Raw
Say "`nQueda provocada: código $code"
Say $t
if ($t -notmatch 'CAIU depois de abrir') { $failed = $true }

# O app abre de verdade?
$p = Start-Process $exe -PassThru
Start-Sleep 8
Say "`nApp aberto depois de 8 s: $(-not $p.HasExited)"
if ($p.HasExited) { $failed = $true } else { $p.Kill($true) }
Copy-Item "$env:NEXUS_DIR\logs\nexus.log" $out -ErrorAction SilentlyContinue
Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = 'Application Error' } -MaxEvents 5 -ErrorAction SilentlyContinue | Where-Object Message -Match nexus | ForEach-Object { Say $_.Message }
if ($env:GITHUB_STEP_SUMMARY) { "```````n$(Get-Content $sum -Raw)`n``````" | Add-Content $env:GITHUB_STEP_SUMMARY }
Remove-Item "$out\dados" -Recurse -Force -ErrorAction SilentlyContinue
if ($failed) { throw 'Alguma conferência falhou; veja acima.' }
