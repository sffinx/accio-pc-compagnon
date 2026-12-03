# Essai du canal de l'interface, du pare-feu et du diagnostic avec le service d'essai (droits
# d'administrateur, une seule UAC). Ne touche pas aux écrans.
#
# Avant, sans droits d'administrateur :
#   cargo build
#   dans reseau/pont : go build -tags ts_omit_logtail -o ..\..\target\debug\accio-pc-reseau.exe
#   outils/moteur-essai.ps1 -Preparer (moteur d'essai, port 51989) ; Moonlight portable.
#
# Puis, élevé et fenêtre cachée (voir AGENTS.md) :
#   pwsh -File outils/essai-canal-admin.ps1 -Moonlight <dossier de Moonlight portable>
#
# Ce qu'il vérifie :
#   - canal : bonjour, état (moteur prêt, écran relevé dans la session), événements des abonnés ;
#   - client de la session 0 (tâche planifiée du compte système) refusé ;
#   - pare-feu : depuis WSL (réseau local), port de base du moteur fermé avant, ouvert après
#     `pare_feu::installer`, administration (base + 1) toujours fermée ; deuxième installation
#     identique ; règles d'invite du moteur d'essai retirées ; plus aucune règle après le retrait ;
#   - association par le canal : Moonlight appairé avec le code donné, appareil listé, puis retiré ;
#   - accès partout : pause, reprise, connexion ; le lien n'est que dans l'état du canal (ni dans
#     le journal du service, ni dans ce rapport : seul son hôte y est noté) ;
#   - réglage gardé ; rapport de diagnostic lisible par l'utilisateur de la console, sans adresse,
#     lien, compte, ni nom du PC ou de l'utilisateur ;
#   - réparer : pare-feu posé, moteur relancé puis prêt ;
#   - service retiré : canal fermé.
# Rapport : %LOCALAPPDATA%\AccioPC-dev\essais\essai-canal-<date>.txt, journaux à côté.

#Requires -RunAsAdministrator
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Moonlight
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$depot = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $depot 'target\debug\accio-pc.exe'
$pont = Join-Path $depot 'target\debug\accio-pc-reseau.exe'
$moteur = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moteur'
$sunshine = Join-Path $moteur 'sunshine.exe'
$racine = Join-Path $env:ProgramData 'AccioPC-essai'
$journalService = Join-Path $racine 'service.log'
$moonlightEssai = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moonlight'
$moonlightExe = Join-Path $moonlightEssai 'Moonlight.exe'
$sortieEssais = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-canal-{0:yyyy-MM-dd-HHmmss}' -f (Get-Date)
$rapport = Join-Path $sortieEssais "$nom.txt"
$base = 51989
. (Join-Path $PSScriptRoot 'commun-essais.ps1')

foreach ($requis in $exe, $pont, $sunshine, (Join-Path $moteur 'accio-essai.json'), (Join-Path $Moonlight 'Moonlight.exe'), (Join-Path $Moonlight 'portable.dat')) {
    if (-not (Test-Path $requis)) { throw "Absent : $requis (voir l'en-tête de ce script)" }
}
New-Item -ItemType Directory -Force $sortieEssais | Out-Null
Set-Content -Path $rapport -Value '' -Encoding utf8
function Write-Note([string] $texte) {
    $ligne = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $texte
    Add-Content -Path $rapport -Value $ligne -Encoding utf8
    Write-Output $ligne
}
function Wait-Condition([scriptblock] $condition, [int] $secondes) {
    $fin = (Get-Date).AddSeconds($secondes)
    while ((Get-Date) -lt $fin) {
        if (& $condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    [bool](& $condition)
}
# Une demande au canal ; rend la réponse (objet) et le bonjour. Rien n'est noté tel quel : la
# réponse peut contenir le lien de connexion.
function Invoke-Canal([string] $demande, [string] $parametres) {
    $arguments = @('essai-canal', $demande)
    if ($parametres) { $arguments += $parametres }
    $r = Invoke-AccioPC $exe $arguments 90
    $messages = @($r.Lignes | ForEach-Object { try { $_ | ConvertFrom-Json -Depth 20 } catch { $null } } | Where-Object { $_ })
    [pscustomobject]@{
        Code     = $r.Code
        Bonjour  = $messages | Where-Object { $_.evenement -eq 'bonjour' } | Select-Object -First 1
        Reponse  = $messages | Where-Object { $_.id -eq 1 } | Select-Object -First 1
        Erreur   = if ($r.Code -ne 0) { ($r.Lignes | Where-Object { $_ -notmatch '^\{' }) -join ' ' } else { '' }
    }
}
function Get-Etat { (Invoke-Canal 'etat').Reponse.donnees }
# Lien noté par son hôte seulement
function Get-HoteLien($lien) { if ($lien) { ([Uri] $lien).Host } else { 'aucun' } }
function Test-PortDepuisWsl([int] $port) {
    $sortie = & wsl.exe -d Ubuntu -e nc -vz -w 3 $script:hoteWsl $port 2>&1
    [pscustomobject]@{ Ouvert = ($LASTEXITCODE -eq 0); Sortie = (($sortie | Out-String).Trim() -replace '\s+', ' ') }
}
function Get-ProcessusChemin([string] $chemin) {
    @(Get-CimInstance Win32_Process -Filter "Name = '$(Split-Path $chemin -Leaf)'" | Where-Object { $_.ExecutablePath -eq $chemin })
}

Stop-EssaisFiges $Moonlight | ForEach-Object { Write-Note $_ }
Stop-EssaisFiges $moonlightEssai | ForEach-Object { Write-Note $_ }
if (Test-Path $moonlightEssai) { Remove-Item $moonlightEssai -Recurse -Force }
New-Item -ItemType Directory $moonlightEssai | Out-Null
Get-ChildItem $Moonlight | Where-Object { $_.Name -notin 'Moonlight Game Streaming Project', 'cache' -and $_.Name -notlike 'Moonlight-*.log' } |
    Copy-Item -Destination $moonlightEssai -Recurse
Remove-RestesEssai $exe $sortieEssais $nom | ForEach-Object { Write-Note $_ }
if (Test-Path $racine) { Remove-Item $racine -Recurse -Force }
# Le service y relève l'écran ; retiré à la fin s'il n'existait pas avant
$dossierEcran = Join-Path $env:ProgramData 'Accio PC'
$dossierEcranAvant = Test-Path $dossierEcran
$script:hoteWsl = (Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object InterfaceAlias -like 'vEthernet (WSL*' | Select-Object -First 1).IPAddress
Write-Note "Adresse du PC vue de WSL : $(if ($script:hoteWsl) { 'trouvée' } else { 'absente (essai réseau du pare-feu sauté)' })"
Write-Note "Règles visant le moteur d'essai avant l'essai : $((& $exe essai-pare-feu lister) -join ' | ')"

# Journal détaillé du moteur pendant l'essai : il note chaque étape d'un appairage
$conf = Join-Path $moteur 'config\sunshine.conf'
function Set-JournalMoteur([string] $niveau) {
    $lignes = @(Get-Content $conf | Where-Object { $_ -notmatch '^\s*min_log_level\s*=' }) + "min_log_level = $niveau"
    [IO.File]::WriteAllText($conf, ($lignes -join "`r`n") + "`r`n", [Text.UTF8Encoding]::new($false))
}
Set-JournalMoteur 'debug'

$ecoute = $null
try {
    $t = Get-Date
    $r = Invoke-AccioPC $exe @('essai-service', 'installer') 90
    Write-Note ('Service d''essai : {0} (code {1}, {2:N1} s)' -f $r.Sortie, $r.Code, ((Get-Date) - $t).TotalSeconds)
    if ($r.Code -ne 0) { throw 'Installation du service impossible' }

    # Abonné pendant tout l'essai : chaque événement est gardé (lien remplacé par son hôte)
    $fichierEvenements = Join-Path $sortieEssais "$nom-evenements-brut.txt"
    $ecoute = Start-Process -FilePath $exe -ArgumentList 'essai-canal ecouter 240' -WindowStyle Hidden -PassThru -RedirectStandardOutput $fichierEvenements -RedirectStandardError (Join-Path $sortieEssais "$nom-evenements-erreurs.txt")

    # 1. État : moteur prêt, écran relevé dans la session
    $pret = Wait-Condition { (Get-Etat).moteur.etat -eq 'pret' } 90
    $e = Get-Etat
    Write-Note ('Moteur prêt : {0} ({1:N1} s après l''installation) ; accès partout : {2} ; écran : {3}, modes {4}' -f $pret, ((Get-Date) - $t).TotalSeconds,
        $e.acces.etat, $e.ecran.definition_pc, (($e.ecran.modes.PSObject.Properties | ForEach-Object { "$($_.Name) $($_.Value)" }) -join ', '))
    $b = (Invoke-Canal 'etat').Bonjour
    Write-Note "Bonjour : protocole $($b.protocole), version $($b.version)"

    # 2. Client de la session 0 : refusé
    $tache = 'AccioPCEssaiCanalSession0'
    $sortieTache = Join-Path $sortieEssais "$nom-session0.txt"
    $cmd = Join-Path $sortieEssais "$nom-session0.cmd"
    Set-Content -Path $cmd -Encoding ascii -Value "@`"$exe`" essai-canal etat > `"$sortieTache`" 2>&1`r`n@echo code %errorlevel% >> `"$sortieTache`""
    $dejaJournal = @(Get-Content $journalService).Count
    schtasks /Create /TN $tache /SC ONCE /ST 23:59 /RU SYSTEM /TR "`"$cmd`"" /F | Out-Null
    schtasks /Run /TN $tache | Out-Null
    Wait-Condition { (Test-Path $sortieTache) -and ((Get-Content $sortieTache -Raw) -match 'code \d') } 30 | Out-Null
    schtasks /Delete /TN $tache /F | Out-Null
    $refus = @(Get-Content $journalService | Select-Object -Skip $dejaJournal | Select-String 'client refusé' | ForEach-Object { $_.Line.Substring(24) })
    Write-Note "Client en session 0 : $(((Get-Content $sortieTache) -join ' ') -replace '\{.*\}', '{…}') ; journal : $($refus -join ' ; ')"
    Remove-Item $cmd, $sortieTache -ErrorAction SilentlyContinue

    # 3. Pare-feu, vu du réseau local (WSL)
    if ($script:hoteWsl) {
        $avant = Test-PortDepuisWsl $base
        Write-Note "Port $base depuis WSL avant les règles : $(if ($avant.Ouvert) { 'ouvert' } else { 'fermé' }) ($($avant.Sortie))"
    }
    $r = Invoke-AccioPC $exe @('essai-pare-feu', 'installer') 30
    Write-Note "Pare-feu, installation : $($r.Sortie)"
    $r = Invoke-AccioPC $exe @('essai-pare-feu', 'installer') 30
    Write-Note "Pare-feu, deuxième installation : $($r.Sortie)"
    $regles = @(& $exe essai-pare-feu lister)
    Write-Note "Règles : $($regles.Count)"
    $regles | ForEach-Object { Write-Note "  $_" }
    if ($script:hoteWsl) {
        foreach ($p in $base, ($base + 1), ($base - 5), ($base + 21)) {
            $test = Test-PortDepuisWsl $p
            Write-Note "  Port $p depuis WSL : $(if ($test.Ouvert) { 'ouvert' } else { 'fermé' }) ($($test.Sortie))"
        }
    }

    # 4. Association par le canal, Moonlight appairé avec le code donné. Un second essai si
    # Moonlight ne termine pas l'appairage (constaté deux fois le 2026-12-03 : sur ce PC, il
    # trouve aussi par mDNS les autres Sunshine et change d'adresse en cours de route)
    for ($tentative = 1; $tentative -le 2; $tentative++) {
    $a = Invoke-Canal 'association.demarrer'
    $d = $a.Reponse.donnees
    # essai-canal remplace le QR code par sa taille : « <svg… N octets> »
    Write-Note ('Association : ok {0} ; QR code {1} ; code manuel {2} ; expire dans {3} s' -f $a.Reponse.ok, $d.qr_svg,
        $(if ($null -eq $d.code) { 'aucun' } else { $d.code }), ($d.expire_a - [DateTimeOffset]::Now.ToUnixTimeSeconds()))
    Write-Note "  État : $((Get-Etat).association.etat)"
    $t = Get-Date
    $paire = Start-Process -FilePath $moonlightExe -WorkingDirectory $moonlightEssai -PassThru -ArgumentList "pair 127.0.0.1:$base --pin $($d.essai_code)" `
        -RedirectStandardOutput (Join-Path $sortieEssais "$nom-moonlight-appairage.txt") -RedirectStandardError (Join-Path $sortieEssais "$nom-moonlight-appairage-erreurs.txt")
    $appaire = Wait-Condition { (Get-Etat).association.etat -eq 'appaire' } 60
    $e = Get-Etat
    Write-Note ('  Appairage de Moonlight : {0} ({1:N1} s) ; association {2}, appareil « {3} » ; appareils : {4}' -f $appaire, ((Get-Date) - $t).TotalSeconds,
        $e.association.etat, $e.association.appareil, (($e.appareils | ForEach-Object { "$($_.nom) ($($_.id.Length) car.)" }) -join ', '))
    if (-not $paire.WaitForExit(5000)) { Stop-Process -Id $paire.Id -Force; $paire.WaitForExit(5000) | Out-Null }
    if ($appaire) { break }
    $raison = @(Get-Content $journalService | Select-String 'Association :' | Select-Object -Last 2 | ForEach-Object { $_.Line.Substring(24) })
    # Étapes de l'appairage vues par le moteur (sans code ni certificat)
    $etapes = @(Get-ChildItem (Join-Path $moteur 'config') -Filter 'sunshine.log*' | ForEach-Object { Get-Content $_.FullName } |
        Select-String -Pattern 'phrase -- |/pair' | Select-Object -Last 12 | ForEach-Object { ($_.Line -replace '^\[[^\]]+\]: ', '').Trim() })
    Write-Note "  Essai $tentative non abouti : $($raison -join ' ; ') ; étapes vues par le moteur : $($etapes -join ' | ')"
    }
    $an = Invoke-Canal 'association.annuler'
    Write-Note "  Annulation ensuite : ok $($an.Reponse.ok) ; état $((Get-Etat).association.etat)"

    # 5. Accès partout : pause, reprise, connexion ; lien dans l'état seulement
    $publie = Wait-Condition { (Get-Etat).acces.lien } 30
    $e = Get-Etat
    Write-Note "Accès partout : $($e.acces.etat) ; lien publié : $publie (hôte $(Get-HoteLien $e.acces.lien))"
    foreach ($c in 'acces.pause', 'acces.reprise', 'acces.connexion') {
        $r = Invoke-Canal $c
        Start-Sleep -Seconds 3
        # Après `connexion`, le pont prépare un lien neuf (5 à 10 s)
        if ($c -eq 'acces.connexion') { Wait-Condition { (Get-Etat).acces.lien } 20 | Out-Null }
        $e = Get-Etat
        Write-Note "  $c : ok $($r.Reponse.ok) $($r.Reponse.erreur) ; état $($e.acces.etat) ; lien $(Get-HoteLien $e.acces.lien)"
    }
    $r = Invoke-Canal 'acces.rappel_vu'
    Write-Note "  acces.rappel_vu : ok $($r.Reponse.ok) ; appareil resté dans la liste : $((Get-Etat).acces.appareil_reste_liste)"

    # 6. Réglages
    $r = Invoke-Canal 'reglages.ecrire' '{"cle":"mises_a_jour_auto","valeur":false}'
    $garde = (Get-Content (Join-Path $racine 'compagnon.json') -Raw | ConvertFrom-Json).reglages.mises_a_jour_auto
    Write-Note "Réglage écrit : ok $($r.Reponse.ok) ; état $((Get-Etat).reglages.mises_a_jour_auto) ; gardé dans le fichier : $(-not $garde)"
    $r = Invoke-Canal 'reglages.ecrire' '{"cle":"inconnu","valeur":true}'
    Write-Note "Réglage inconnu : ok $($r.Reponse.ok), « $($r.Reponse.erreur) »"

    # 7. Diagnostic
    $r = Invoke-Canal 'diagnostic.creer'
    $chemin = $r.Reponse.donnees.chemin
    Write-Note "Diagnostic : ok $($r.Reponse.ok) ; $(Split-Path $chemin -Leaf)"
    if ($chemin -and (Test-Path $chemin)) {
        $texte = Get-Content $chemin -Raw
        $fuites = @()
        foreach ($motif in @('https?://', '\b(?!127\.0\.0\.1)\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}\b', '@', [regex]::Escape($env:COMPUTERNAME), [regex]::Escape((Get-CimInstance Win32_ComputerSystem).UserName.Split('\')[-1]), 'ts\.net')) {
            if ($texte -match $motif) { $fuites += $motif }
        }
        $acl = (Get-Acl $chemin).Access | ForEach-Object { '{0} {1}' -f $_.IdentityReference, $_.FileSystemRights }
        Write-Note "  $(@($texte -split "`n").Count) lignes ; sections : $((([regex]::Matches($texte, '(?m)^== (.+)$') | ForEach-Object { $_.Groups[1].Value.Trim() }) -join ', ')) ; données personnelles trouvées : $(if ($fuites) { $fuites -join ', ' } else { 'aucune' })"
        Write-Note "  Droits : $($acl -join ' ; ')"
        Copy-Item $chemin (Join-Path $sortieEssais "$nom-diagnostic.txt")
    }

    # 8. Retrait de l'appareil par le canal
    $associe = (Get-Etat).appareils | Where-Object nom -like 'iPhone*' | Select-Object -Last 1
    $id = $associe.id
    $r = Invoke-Canal 'appareils.retirer' (@{ id = $id } | ConvertTo-Json -Compress)
    Write-Note "Retrait de l'appareil « $($associe.nom) » : ok $($r.Reponse.ok) $($r.Reponse.erreur) ; appareils : $(@((Get-Etat).appareils).Count)"
    $r = Invoke-Canal 'appareils.retirer' '{"id":"inconnu"}'
    Write-Note "Retrait d'un appareil inconnu : « $($r.Reponse.erreur) »"

    # 9. Réparer : pare-feu posé, moteur relancé puis prêt
    $avantMoteur = @(Get-ProcessusChemin $sunshine | ForEach-Object ProcessId)
    $t = Get-Date
    $r = Invoke-Canal 'reparer'
    $relance = Wait-Condition { @(Get-ProcessusChemin $sunshine | Where-Object { $_.ProcessId -notin $avantMoteur }).Count -ge 1 } 40
    $pret = Wait-Condition { (Get-Etat).moteur.etat -eq 'pret' } 90
    Write-Note ('Réparer : ok {0} {1} ; moteur relancé {2}, prêt {3} ({4:N1} s) ; règles : {5}' -f $r.Reponse.ok, $r.Reponse.erreur, $relance, $pret, ((Get-Date) - $t).TotalSeconds, @(& $exe essai-pare-feu lister).Count)
    Write-Note "Demande inconnue : « $((Invoke-Canal 'autre').Reponse.erreur) »"
}
finally {
    if ($ecoute -and -not $ecoute.HasExited) { Stop-Process -Id $ecoute.Id -Force }
    Set-JournalMoteur 'info'
    $t = Get-Date
    $r = Invoke-AccioPC $exe @('essai-service', 'retirer') 90
    Write-Note ('Retrait du service : {0} ({1:N1} s)' -f $r.Sortie, ((Get-Date) - $t).TotalSeconds)
    $apres = Invoke-Canal 'etat'
    Write-Note "Canal après le retrait : code $($apres.Code) ($($apres.Erreur))"
    $r = Invoke-AccioPC $exe @('essai-pare-feu', 'retirer') 30
    Write-Note "Pare-feu, retrait : $($r.Sortie) ; règles restantes : $(@(& $exe essai-pare-feu lister).Count)"
    if ($script:hoteWsl) {
        $test = Test-PortDepuisWsl $base
        Write-Note "Port $base depuis WSL après le retrait : $(if ($test.Ouvert) { 'ouvert' } else { 'fermé' }) (moteur arrêté)"
    }
    $brut = Join-Path $sortieEssais "$nom-evenements-brut.txt"
    if (Test-Path $brut) {
        $evenements = @(Get-Content $brut | ForEach-Object { try { $_ | ConvertFrom-Json -Depth 20 } catch { $null } } | Where-Object { $_.evenement -eq 'etat' })
        $resume = $evenements | ForEach-Object { 'moteur {0}, accès {1}{2}, association {3}, appareils {4}' -f $_.moteur.etat, $_.acces.etat, $(if ($_.acces.lien) { ' (lien)' } else { '' }), $_.association.etat, @($_.appareils).Count } |
            Select-Object -Unique
        Write-Note "Événements « etat » reçus par l'abonné : $($evenements.Count) ; différents : $(@($resume).Count)"
        $resume | ForEach-Object { Write-Note "  $_" }
        # Le fichier brut contient le lien : supprimé
        Remove-Item $brut
    }
    if (Test-Path $journalService) {
        $journal = @(Get-Content $journalService)
        $journal | Set-Content (Join-Path $sortieEssais "$nom-service.txt") -Encoding utf8
        $fuites = @($journal | Select-String -Pattern 'http', '100\.\d+\.\d+', 'fd7a:', '@')
        Write-Note "Journal du service : $($journal.Count) lignes ; lien, adresse ou compte : $($fuites.Count)"
    }
    Get-ProcessusChemin $moonlightExe | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
    if (Test-Path $moonlightEssai) { Remove-Item $moonlightEssai -Recurse -Force -ErrorAction SilentlyContinue }
    if (Test-Path $racine) { Remove-Item $racine -Recurse -Force }
    if (-not $dossierEcranAvant -and (Test-Path $dossierEcran)) { Remove-Item $dossierEcran -Recurse -Force }
    Write-Note "Restes : service $([bool](Get-Service AccioPCEssai -ErrorAction SilentlyContinue)), dossier d'essai $(Test-Path $racine), dossier Accio PC $(Test-Path $dossierEcran)"
    Write-Note 'FIN'
}
