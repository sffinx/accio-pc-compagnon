# Essai réel du canal à double certificat (collage), sans droits d'administrateur ni service :
# moteur d'essai neuf (outils/moteur-essai.ps1, boucle locale), client d'essai neuf appairé par
# `accio-pc essai-association`, canal lancé seul (`accio-pc essai-collage serveur`).
#
# Avant :
#   cargo build
#   pwsh -File outils/construire-moteur.ps1 (moteur dans target\engine)
#
#   pwsh -File outils/essai-collage.ps1 -ClientEssai <dossier du client d'essai portable>
#   pwsh -File outils/essai-collage.ps1 -Service (élevé, sans pilote ni client externe)
#
# Ce qu'il vérifie :
#   - clé du moteur créée chiffrée par DPAPI (`cle.dpapi`), aucune clé en clair ; le moteur
#     l'utilise (appairage en HTTPS) et le canal la lit ;
#   - certificat RSA du client d'essai, par le client Rust du canal : coller (presse-papiers
#     de Windows relu), copier, compteur, rapport, messages versionnés (bonjour, état du PC, modes
#     de l'écran, choix, ping) ;
#   - OpenSSL, comme l'appli : TLS 1.3 et 1.2 avec le certificat du client d'essai, certificat du
#     PC identique à celui du moteur ; sans certificat ou avec un certificat inconnu : refusé ;
#   - code manuel : faux code refusé (essais restants), bon code accepté une seule fois ;
#   - journal du canal sans texte collé ni code.
# Le texte du presse-papiers de la session est gardé puis remis.
# Rapport : %LOCALAPPDATA%\AccioPC-dev\essais\essai-collage-<date>.txt, journaux à côté.

[CmdletBinding(DefaultParameterSetName = 'Local')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Local')][string] $ClientEssai,
    [Parameter(Mandatory, ParameterSetName = 'Service')][switch] $Service
)

$ErrorActionPreference = 'Stop'
if ($Service) {
    & (Join-Path $PSScriptRoot 'essai-collage-service.ps1')
    return
}

[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$depot = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $depot 'target\debug\accio-pc.exe'
$moteurEssai = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moteur'
$config = Join-Path $moteurEssai 'config'
$dossierClient = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moonlight'
$exeClient = Join-Path $dossierClient 'Moonlight.exe'
$sortieEssais = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-collage-{0:yyyy-MM-dd-HHmmss}' -f (Get-Date)
$rapport = Join-Path $sortieEssais "$nom.txt"
$journalServeur = Join-Path $sortieEssais "$nom-canal.txt"
# Clés du client d'essai, le temps de l'essai seulement
$cles = Join-Path ([IO.Path]::GetTempPath()) "accio-$nom"
$openssl = 'C:\Program Files\Git\usr\bin\openssl.exe'
$port = 51986
$adresse = "127.0.0.1:$port"
. (Join-Path $PSScriptRoot 'commun-essais.ps1')

foreach ($requis in $exe, (Join-Path $depot 'target\engine\accio-pc-moteur.exe'), (Join-Path $ClientEssai 'Moonlight.exe'),
    (Join-Path $ClientEssai 'portable.dat'), $openssl) {
    if (-not (Test-Path $requis)) { throw "Absent : $requis (voir l'en-tête de ce script)" }
}
New-Item -ItemType Directory -Force $sortieEssais | Out-Null
Set-Content -Path $rapport -Value '' -Encoding utf8
$echecs = 0
function Write-Note([string] $texte) {
    $ligne = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $texte
    Add-Content -Path $rapport -Value $ligne -Encoding utf8
    Write-Output $ligne
}
function Test-Point([string] $quoi, [bool] $ok, [string] $detail) {
    if (-not $ok) { $script:echecs++ }
    Write-Note ('{0} {1}{2}' -f $(if ($ok) { 'OK    ' } else { 'ÉCHEC ' }), $quoi, $(if ($detail) { " : $detail" }))
}
function Wait-Condition([scriptblock] $condition, [int] $secondes) {
    $fin = (Get-Date).AddSeconds($secondes)
    while ((Get-Date) -lt $fin) {
        if (& $condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    [bool](& $condition)
}
function Invoke-Client([string[]] $arguments) {
    Invoke-AccioPC $exe (@('essai-collage', $adresse) + $arguments) 60
}
# OpenSSL comme l'appli : une demande, la réponse du PC
function Invoke-OpenSsl([string] $demande, [string[]] $options) {
    $psi = [Diagnostics.ProcessStartInfo]::new($openssl)
    foreach ($a in @('s_client', '-connect', $adresse, '-quiet', '-ign_eof') + $options) { $psi.ArgumentList.Add($a) }
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $p = [Diagnostics.Process]::Start($psi)
    $sortie = $p.StandardOutput.ReadToEndAsync()
    $erreurs = $p.StandardError.ReadToEndAsync()
    $p.StandardInput.Write($demande)
    $p.StandardInput.Close()
    if (-not $p.WaitForExit(20000)) { $p.Kill($true) }
    $p.WaitForExit()
    [pscustomobject]@{ Sortie = $sortie.Result.Trim(); Erreurs = ($erreurs.Result -replace '\s+', ' ').Trim() }
}
function Get-Empreinte([string] $pem) {
    ((& $openssl x509 -in $pem -noout -fingerprint -sha256) -replace '^.*=', '').Trim()
}

$texteAvant = $null
$serveur = $null
try {
    Stop-EssaisFiges $dossierClient | ForEach-Object { Write-Note $_ }
    $texteAvant = Get-Clipboard -Raw

    # --- Moteur d'essai neuf : clé chiffrée ---
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'moteur-essai.ps1') -Supprimer | ForEach-Object { Write-Note $_ }
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'moteur-essai.ps1') -BoucleLocale | ForEach-Object { Write-Note $_ }
    if ($LASTEXITCODE -ne 0) { throw 'moteur d''essai non démarré' }
    $cleChiffree = Join-Path $config 'cle.dpapi'
    $cleCreee = Wait-Condition { Test-Path $cleChiffree } 15
    $octets = if ($cleCreee) { [IO.File]::ReadAllBytes($cleChiffree) } else { [byte[]]@() }
    $enClair = [Text.Encoding]::ASCII.GetString($octets) -match 'PRIVATE KEY'
    Test-Point 'Clé du moteur chiffrée par DPAPI' ($cleCreee -and -not $enClair -and -not (Test-Path (Join-Path $config 'cle.pem'))) `
        "cle.dpapi $($octets.Length) octets, en clair : $enClair, cle.pem : $(Test-Path (Join-Path $config 'cle.pem'))"

    # --- Client d'essai neuf, appairé ---
    if (Test-Path $dossierClient) { Remove-Item $dossierClient -Recurse -Force }
    New-Item -ItemType Directory $dossierClient | Out-Null
    Get-ChildItem $ClientEssai | Where-Object { $_.Name -notin 'Moonlight Game Streaming Project', 'cache' -and $_.Name -notlike 'Moonlight-*.log' } |
        Copy-Item -Destination $dossierClient -Recurse
    $sortieAssociation = Join-Path $sortieEssais "$nom-association.txt"
    $association = Start-Process -FilePath $exe -ArgumentList 'essai-association' -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput $sortieAssociation -RedirectStandardError (Join-Path $sortieEssais "$nom-association-erreurs.txt")
    $vu = Wait-Condition { (Get-Content $sortieAssociation -Raw -ErrorAction SilentlyContinue) -match 'Code d''appairage : (\d{4})' } 20
    if (-not $vu) { throw 'essai-association : aucun code' }
    $pin = [regex]::Match((Get-Content $sortieAssociation -Raw), 'Code d''appairage : (\d{4})').Groups[1].Value
    $paire = Start-Process -FilePath $exeClient -WorkingDirectory $dossierClient -PassThru -ArgumentList "pair 127.0.0.1:51989 --pin $pin" `
        -RedirectStandardOutput (Join-Path $sortieEssais "$nom-client.txt") -RedirectStandardError (Join-Path $sortieEssais "$nom-client-erreurs.txt")
    $appaire = Wait-Condition { $association.HasExited } 90
    if (-not $paire.WaitForExit(30000)) { $paire.Kill($true) }
    $resultat = (Get-Content $sortieAssociation -Raw) -match 'Appairé'
    Test-Point 'Client d''essai appairé au moteur (HTTPS avec la clé chiffrée)' ($appaire -and $resultat)
    if (-not $resultat) { throw 'appairage impossible' }

    # Certificat et clé du client d'essai (sa config, format Qt)
    $conf = Get-Content (Join-Path $dossierClient 'Moonlight Game Streaming Project\Moonlight.ini') -Raw
    New-Item -ItemType Directory -Force $cles | Out-Null
    foreach ($champ in 'certificate', 'key') {
        $m = [regex]::Match($conf, "(?m)^$champ=`"?@ByteArray\((.*)\)`"?\r?$")
        if (-not $m.Success) { throw "client d'essai : $champ absent" }
        Set-Content -Path (Join-Path $cles "$champ.pem") -Value ($m.Groups[1].Value -replace '\\n', "`n") -Encoding ascii -NoNewline
    }
    $certificat = Join-Path $cles 'certificate.pem'
    $cle = Join-Path $cles 'key.pem'
    $certificatPc = Join-Path $config 'certificat.pem'
    Write-Note "Client d'essai : $((& $openssl x509 -in $certificat -noout -text | Select-String 'Public-Key|Version:|Signature Algorithm' | Select-Object -First 3 | ForEach-Object { $_.Line.Trim() }) -join ', ')"

    # --- Canal seul ---
    $serveur = Start-Process -FilePath $exe -ArgumentList "essai-collage serveur `"$config`" $port 240" -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput $journalServeur -RedirectStandardError (Join-Path $sortieEssais "$nom-canal-erreurs.txt")
    if (-not (Wait-Condition { (Get-Content $journalServeur -Raw -ErrorAction SilentlyContinue) -match 'écoute' } 20)) {
        throw "canal non démarré : $(Get-Content (Join-Path $sortieEssais "$nom-canal-erreurs.txt") -Raw)"
    }
    $code = [regex]::Match((Get-Content $journalServeur -Raw), 'Code manuel : ([A-Z0-9-]{14})').Groups[1].Value
    Test-Point 'Canal à l''écoute, identité du moteur lue (DPAPI)' $true

    # --- Anciens messages, client Rust ---
    $texte = "Essai Accio PC é ✓`nligne 2"
    $r = Invoke-Client @($certificatPc, $certificat, $cle, 'coller', $texte)
    $collé = Get-Clipboard -Raw
    Test-Point 'MBCLIP1 : coller sur le PC' ($r.Code -eq 0 -and $r.Sortie -eq 'OK' -and $collé -eq "Essai Accio PC é ✓`r`nligne 2") `
        "réponse « $($r.Sortie) », presse-papiers de Windows $(if ($collé -eq "Essai Accio PC é ✓`r`nligne 2") { 'identique, fins de ligne CRLF' } else { 'différent' })"
    # L'aide est maintenant propriétaire du presse-papiers : une autre appli qui copie ne doit pas
    # l'attendre (5 s avant le correctif du 2026-12-03)
    $duree = Measure-Command { Set-Clipboard -Value "Copie depuis le PC`r`nfin" }
    Test-Point 'Copier dans une autre appli après un collage : sans attente' ($duree.TotalMilliseconds -lt 1000) "$([int]$duree.TotalMilliseconds) ms"
    $r = Invoke-Client @($certificatPc, $certificat, $cle, 'copier')
    Test-Point 'MBCOPY1 : copier depuis le PC' ($r.Code -eq 0 -and ($r.Lignes -join "`n") -match '^22 caractères :\nCopie depuis le PC\nfin$') "$($r.Sortie)"
    $r1 = Invoke-Client @($certificatPc, $certificat, $cle, 'seq')
    Set-Clipboard -Value 'autre'
    $r2 = Invoke-Client @($certificatPc, $certificat, $cle, 'seq')
    $n1 = [regex]::Match($r1.Sortie, '^MBSEQ (\d+)$').Groups[1].Value
    $n2 = [regex]::Match($r2.Sortie, '^MBSEQ (\d+)$').Groups[1].Value
    Test-Point 'MBSEQ1 : compteur du presse-papiers' ($n1 -and $n2 -and [long]$n2 -gt [long]$n1) "$($r1.Sortie) puis $($r2.Sortie)"
    $diag = Join-Path $cles 'rapport.json'
    '{"appli":"essai","etapes":[1,2,3]}' | Set-Content -Path $diag -Encoding utf8NoBOM -NoNewline
    $r = Invoke-Client @($certificatPc, $certificat, $cle, 'diag', $diag)
    $recu = Wait-Condition { (Get-Content $journalServeur -Raw) -match 'Rapport de .* JSON lisible' } 5
    Test-Point 'MBDIAG1 : rapport de l''appli' ($r.Sortie -eq 'OK' -and $recu) "$($r.Sortie)"

    # --- Messages versionnés ---
    $r = Invoke-Client @($certificatPc, $certificat, $cle, 'sync', '5', 'cote')
    $messages = @($r.Lignes | ForEach-Object { try { $_ | ConvertFrom-Json -Depth 10 } catch { $null } } | Where-Object { $_ })
    $types = ($messages | ForEach-Object { $_.type }) -join ', '
    $bonjour = $messages | Where-Object type -eq 'bonjour' | Select-Object -First 1
    $modes = $messages | Where-Object type -eq 'ecran.modes' | Select-Object -Last 1
    $choix = $messages | Where-Object type -eq 'ecran.choix' | Select-Object -First 1
    Test-Point 'ACCIO1 : bonjour, état du PC, modes, choix, ping' (
        $bonjour.protocole -eq 1 -and ($messages.type -contains 'pc.etat') -and $modes.modes.cote -eq 'ok' -and
        $modes.choix -eq 'cote' -and $choix.mode -eq 'cote' -and $null -eq $choix.raison -and ($messages.type -contains 'pong')) `
        "$($messages.Count) messages : $types ; appareil « $($bonjour.appareil) »"

    # --- OpenSSL, comme l'appli ---
    foreach ($version in '-tls1_3', '-tls1_2') {
        $o = Invoke-OpenSsl "MBSEQ1`n" @($version, '-cert', $certificat, '-key', $cle)
        Test-Point "OpenSSL $version, certificat du client d'essai" ($o.Sortie -match '^MBSEQ \d+$') "« $($o.Sortie) »"
    }
    # Certificat présenté (sans -quiet, qui ne l'affiche pas)
    $presente = Join-Path $cles 'presente.pem'
    $psi = [Diagnostics.ProcessStartInfo]::new($openssl)
    foreach ($a in 's_client', '-connect', $adresse, '-showcerts', '-cert', $certificat, '-key', $cle) { $psi.ArgumentList.Add($a) }
    $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true
    $p = [Diagnostics.Process]::Start($psi); $s = $p.StandardOutput.ReadToEndAsync(); $null = $p.StandardError.ReadToEndAsync()
    $p.StandardInput.Close(); if (-not $p.WaitForExit(20000)) { $p.Kill($true) }; $p.WaitForExit()
    $pem = [regex]::Match($s.Result, '(?s)-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----').Value
    Set-Content -Path $presente -Value $pem -Encoding ascii
    $e1 = Get-Empreinte $presente
    $e2 = Get-Empreinte $certificatPc
    Test-Point 'Certificat présenté = certificat du moteur' ($e1 -and $e1 -eq $e2) "SHA-256 $($e1.Substring(0, [Math]::Min(23, $e1.Length)))…"
    $o = Invoke-OpenSsl "MBSEQ1`n" @()
    Test-Point 'Sans certificat : refusé' ($o.Sortie -notmatch 'MBSEQ') "$($o.Erreurs.Substring(0, [Math]::Min(140, $o.Erreurs.Length)))"
    $inconnuCle = Join-Path $cles 'inconnu-cle.pem'
    $inconnu = Join-Path $cles 'inconnu.pem'
    & $openssl req -x509 -newkey rsa:2048 -keyout $inconnuCle -out $inconnu -days 1 -nodes -subj '/CN=inconnu' 2>$null
    $o = Invoke-OpenSsl "MBSEQ1`n" @('-cert', $inconnu, '-key', $inconnuCle)
    Test-Point 'Certificat inconnu : refusé' ($o.Sortie -notmatch 'MBSEQ') "$($o.Erreurs.Substring(0, [Math]::Min(140, $o.Erreurs.Length)))"

    # --- Code manuel ---
    $faux = if ($code -eq 'AAAA-AAAA-AAAA') { 'BBBB-BBBB-BBBB' } else { 'AAAA-AAAA-AAAA' }
    $r = Invoke-AccioPC $exe @('essai-collage', $adresse, 'code', $faux) 60
    Test-Point 'Code manuel faux : refusé' ($r.Code -ne 0 -and $r.Sortie -match 'CodeFaux \{ restants: 4 \}') "$($r.Sortie)"
    $r = Invoke-AccioPC $exe @('essai-collage', $adresse, 'code', $code.ToLower().Replace('-', ' ')) 60
    Test-Point 'Code manuel bon (saisi en minuscules) : accepté' ($r.Code -eq 0 -and $r.Sortie -match 'Accepté : \{.*"essai":true') "$($r.Sortie)"
    $r = Invoke-AccioPC $exe @('essai-collage', $adresse, 'code', $code) 60
    Test-Point 'Code manuel : un seul usage' ($r.Sortie -match 'AucunCode') "$($r.Sortie)"

    # --- Journal ---
    # La ligne « Code manuel : » est l'affichage du serveur d'essai, pas le journal
    $journal = @(Get-Content $journalServeur | Where-Object { $_ -and $_ -notmatch '^Code manuel : ' })
    $fuites = @(@('Essai Accio PC', 'Copie depuis le PC', ($code -replace '-', ''), $code) |
        Where-Object { $mot = $_; @($journal | Where-Object { $_.Contains($mot) }).Count -gt 0 })
    Test-Point 'Journal du canal sans texte collé ni code' ($fuites.Count -eq 0) "$($journal.Count) lignes"
}
catch {
    $script:echecs++
    Write-Note "ÉCHEC : $($_.Exception.Message)"
}
finally {
    if ($serveur -and -not $serveur.HasExited) { Stop-Process -Id $serveur.Id -Force -ErrorAction SilentlyContinue }
    Get-CimInstance Win32_Process -Filter "Name = 'accio-pc.exe'" | Where-Object { $_.ExecutablePath -eq $exe -and $_.CommandLine -match 'presse-papiers|essai-association' } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Stop-EssaisFiges $dossierClient | ForEach-Object { Write-Note $_ }
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'moteur-essai.ps1') -Supprimer | ForEach-Object { Write-Note $_ }
    if (Test-Path $dossierClient) { Remove-Item $dossierClient -Recurse -Force -ErrorAction SilentlyContinue }
    if (Test-Path $cles) { Remove-Item $cles -Recurse -Force }
    if ($null -ne $texteAvant) { Set-Clipboard -Value $texteAvant } else { Set-Clipboard -Value $null }
    Write-Note "Presse-papiers remis$(if ($null -eq $texteAvant) { ' (vide : il ne contenait pas de texte)' })"
    Write-Note "Fin : $(if ($echecs) { "$echecs échec(s)" } else { 'tout est OK' })"
}
