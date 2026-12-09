#Requires -Version 7.6
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$chemin = Join-Path $PSScriptRoot '../moteur-natif/source.json'
$amont = Get-Content -LiteralPath $chemin -Raw | ConvertFrom-Json
if ($amont.upstream -cnotmatch '^[0-9a-f]{40}$' -or
    $amont.tree -cnotmatch '^[0-9a-f]{40}$' -or
    $amont.patch_sha256 -cnotmatch '^[0-9a-f]{64}$') {
    throw 'Référence du moteur natif invalide.'
}
$patch = Join-Path $PSScriptRoot '../moteur-natif/accio.patch'
if ((Get-FileHash -LiteralPath $patch -Algorithm SHA256).Hash.ToLowerInvariant() -ne $amont.patch_sha256) {
    throw 'Les adaptations du moteur diffèrent de la référence épinglée.'
}
$base = 'https://api.github.com/repos'
foreach ($depot in 'punktfunk/punktfunk', 'tailscale/tailscale') {
    $reference = Invoke-RestMethod "$base/$depot" -TimeoutSec 30
    $branche = [Uri]::EscapeDataString($reference.default_branch)
    $dernier = Invoke-RestMethod "$base/$depot/commits/$branche" -TimeoutSec 30
    if ($dernier.sha -cnotmatch '^[0-9a-f]{40}$') { throw 'Révision amont invalide.' }
    Write-Output "$depot : dernière révision $($dernier.sha)"
    if ($depot -eq 'punktfunk/punktfunk') {
        Write-Output "Révision intégrée : $($amont.upstream)"
        if ($dernier.sha -ne $amont.upstream) {
            Write-Output 'Écart amont à examiner. La référence et les adaptations restent inchangées avant validation Windows et iOS.'
        }
    }
    $page = 1
    do {
        $avis = @(Invoke-RestMethod "$base/$depot/security-advisories?per_page=100&page=$page" -TimeoutSec 30 | Write-Output)
        foreach ($a in $avis) { Write-Output "Avis $($a.ghsa_id) : $($a.severity), $($a.html_url)" }
        $page++
    } while ($avis.Count -eq 100)
}