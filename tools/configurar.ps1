# Prepara o GitHub para lançar o NEXUS. Rode uma vez, no Windows, com o gh conectado na conta dona do projeto:
#   irm https://raw.githubusercontent.com/EliaxZen/nexus/main/tools/configurar.ps1 | iex
# Lê as chaves do arquivo chaves-nexus.txt no seu computador e não as mostra na tela.
& {
    $repo = 'EliaxZen/nexus'
    function Ok($t) { Write-Host "  OK  $t" -ForegroundColor Green }
    function Falha($t) { Write-Host "  ERRO  $t" -ForegroundColor Red }

    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { Falha 'O gh não está instalado. Rode: winget install GitHub.cli  e depois: gh auth login'; return }
    $admin = gh api "repos/$repo" --jq '.permissions.admin'
    if ("$admin" -ne 'true') { Falha "O gh não está na conta dona do projeto. Rode: gh auth login"; return }

    # O navegador pode ter salvo como "chaves-nexus (1).txt".
    $arq = foreach ($p in 'Downloads', 'Desktop', 'Documents', 'OneDrive\Desktop', 'OneDrive\Documents') {
        Get-ChildItem (Join-Path $HOME $p) -Filter 'chaves-nexus*.txt' -ErrorAction SilentlyContinue
    }
    $arq = $arq | Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
    if (-not $arq) {
        $arq = (Read-Host 'Não achei o chaves-nexus.txt. Arraste o arquivo para esta janela e aperte Enter').Trim('"', "'", ' ')
    }
    if (-not $arq -or -not (Test-Path -LiteralPath $arq)) { Falha 'Arquivo de chaves não encontrado.'; return }
    Write-Host "Chaves: $arq"

    # Cada chave fica logo abaixo da linha "=== Name: NOME".
    $chaves = @{}; $nome = $null
    foreach ($l in Get-Content -LiteralPath $arq) {
        if ($l -match '^=== Name: (\w+)') { $nome = $Matches[1]; $chaves[$nome] = @() }
        elseif ($nome -and $l.Trim()) { $chaves[$nome] += $l.Trim() }
    }
    $nomes = 'NEXUS_SIGN_KEY', 'NEXUS_KEYSTORE_PASSWORD', 'NEXUS_KEYSTORE_B64'
    foreach ($n in $nomes) { if (-not $chaves[$n]) { Falha "O arquivo não tem $n. Use o chaves-nexus.txt original."; return } }

    foreach ($n in $nomes) {
        gh secret set $n -R $repo --body ($chaves[$n] -join "`n") | Out-Null
        if ($LASTEXITCODE) { Falha "Não consegui cadastrar $n."; return }
        Ok "Chave $n cadastrada"
    }

    $ligada = gh api "repos/$repo" --jq '.has_pages'
    $metodo = if ("$ligada" -eq 'true') { 'PUT' } else { 'POST' }
    gh api -X $metodo "repos/$repo/pages" -f build_type=workflow | Out-Null
    if ($LASTEXITCODE) { Falha 'Não consegui ligar a página do convite.'; return }
    gh workflow run site.yml -R $repo | Out-Null
    if ($LASTEXITCODE) { Falha 'A página foi ligada, mas não consegui publicá-la.'; return }
    Ok 'Página do convite ligada (fica pronta em um ou dois minutos)'

    $r = Read-Host 'Lançar a versão agora, para todo mundo poder baixar? (s/n)'
    if ($r -match '^\s*s') {
        gh workflow run lancar.yml -R $repo | Out-Null
        if ($LASTEXITCODE) { Falha 'Não consegui iniciar o lançamento.'; return }
        Ok "Lançamento iniciado. Acompanhe em https://github.com/$repo/actions"
    } else {
        Write-Host "Quando quiser lançar:  gh workflow run lancar.yml -R $repo"
    }
    Write-Host 'Pronto. Guarde o chaves-nexus.txt num lugar seguro.'
}
