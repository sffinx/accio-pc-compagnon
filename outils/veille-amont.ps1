#Requires -Version 7.6
[CmdletBinding()]
param([switch]$Preparer)

$ErrorActionPreference = 'Stop'
$chemin = Join-Path $PSScriptRoot '../moteur/amont.json'
$amont = Get-Content -LiteralPath $chemin -Raw | ConvertFrom-Json
if ($amont.depot -notmatch '^[A-Za-z0-9_-]+/[A-Za-z0-9_.-]+$' -or
    $amont.version -notmatch '^\d+\.\d+\.\d+$' -or $amont.commit -cnotmatch '^[0-9a-f]{40}$') { throw 'Référence du moteur invalide.' }

$base = 'https://api.github.com/repos'
# Le client est suivi pour signalement. Ses mises à jour relèvent du dépôt mobile.
foreach ($depot in @($amont.depot, 'moonlight-stream/moonlight-ios', 'tailscale/tailscale') | Sort-Object -Unique) {
    if ($depot -eq 'moonlight-stream/moonlight-ios') {
        $tags = Invoke-RestMethod "$base/$depot/tags?per_page=1" -TimeoutSec 30
        if (!$tags.Count) { throw 'Aucun repère du client mobile.' }
        Write-Output "$depot : dernier repère $($tags[0].name)"
    } else {
        $publication = Invoke-RestMethod "$base/$depot/releases/latest" -TimeoutSec 30
        Write-Output "$depot : dernière version publiée $($publication.tag_name)"
        if ($depot -eq $amont.depot) { $tag = $publication.tag_name }
    }
    $page = 1
    do {
        $avis = @(Invoke-RestMethod "$base/$depot/security-advisories?per_page=100&page=$page" -TimeoutSec 30 | Write-Output)
        foreach ($a in $avis) { Write-Output "Avis $($a.ghsa_id) : $($a.severity), $($a.html_url)" }
        $page++
    } while ($avis.Count -eq 100)
}
if ($tag -cnotmatch '^v(\d+\.\d+\.\d+)$') { throw 'Format inattendu pour la version publiée du moteur.' }
$version = $Matches[1]
$commit = (Invoke-RestMethod "$base/$($amont.depot)/commits/$tag" -TimeoutSec 30).sha
if ($commit -cnotmatch '^[0-9a-f]{40}$') { throw 'Empreinte du commit amont invalide.' }
if ($version -eq $amont.version) {
    if ($commit -ne $amont.commit) { throw 'Le repère amont a changé de commit à version identique.' }
    Write-Output 'Moteur à jour.'
    return
}
if ([version]$version -lt [version]$amont.version) { throw 'Version amont plus ancienne que la version épinglée.' }
Write-Output "Nouvelle version du moteur : $version ($commit)"
if ($Preparer) {
    $amont.version = $version
    $amont.commit = $commit
    $amont | ConvertTo-Json | Set-Content -LiteralPath $chemin -Encoding utf8
}
