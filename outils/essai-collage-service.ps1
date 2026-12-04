#Requires -Version 7.6
#Requires -RunAsAdministrator
# Partie élevée de l'essai de collage : service d'essai seulement, aucun pilote installé.
# Certificat client synthétique dans l'état du moteur isolé, sans compte ni code journalisé.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$depot = Split-Path $PSScriptRoot -Parent
$cible = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $depot 'target' }
$exe = Join-Path $cible 'debug\accio-pc.exe'
$racine = Join-Path $env:ProgramData 'AccioPC-essai'
$config = Join-Path $racine 'Moteur'
$sortie = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-collage-service-{0:yyyyMMdd-HHmmss}' -f (Get-Date)
$rapport = Join-Path $sortie "$nom.txt"
$cles = Join-Path $sortie "$nom-cles"
$openssl = 'C:\Program Files\Git\usr\bin\openssl.exe'
. (Join-Path $PSScriptRoot 'commun-essais.ps1')
$echecs = 0
$installe = $false
$texteAvant = Get-Clipboard -Raw
function Note([string] $texte) {
    $ligne = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $texte
    Add-Content -LiteralPath $rapport -Value $ligne -Encoding utf8
    Write-Output $ligne
}
function Point([string] $texte, [bool] $ok) {
    if (-not $ok) { $script:echecs++ }
    Note "$(if ($ok) { 'OK' } else { 'ÉCHEC' }) $texte"
}
function Attendre([scriptblock] $condition, [int] $secondes = 60) {
    $fin = [datetime]::UtcNow.AddSeconds($secondes)
    do {
        if (& $condition) { return }
        Start-Sleep -Milliseconds 250
    } while ([datetime]::UtcNow -lt $fin)
    throw 'Délai de vérification dépassé.'
}
function Commande([string[]] $arguments, [string] $programme = $exe) {
    $r = Invoke-AccioPC $programme $arguments 90
    if ($r.Code -ne 0) { throw "Commande échouée (code $($r.Code)) : $($r.Sortie)" }
    return $r
}
function Retirer-DossierEssai([string] $chemin, [string] $attendu) {
    if ([IO.Path]::GetFullPath($chemin) -cne [IO.Path]::GetFullPath($attendu)) {
        throw 'Dossier de nettoyage inattendu.'
    }
    if (Test-Path -LiteralPath $chemin) {
        if ((Get-Item -LiteralPath $chemin).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Nettoyage refusé : lien de répertoire.'
        }
        Remove-Item -LiteralPath $chemin -Recurse -Force
        Note ('Dossier temporaire retiré : ' + (Split-Path $chemin -Leaf))
    }
}
New-Item -ItemType Directory -Force -Path $sortie | Out-Null
if ((Get-Service AccioPCEssai -ErrorAction SilentlyContinue) -or (Test-Path -LiteralPath $racine)) {
    throw 'Un état de service d''essai existe déjà ; ne pas écraser un autre essai.'
}
if (Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\AccioVDD' }) {
    throw 'Pilote d''essai présent : arrêt pour préserver les écrans.'
}
try {
    New-Item -ItemType Directory -Path $cles | Out-Null
    $certificat = Join-Path $cles 'client.pem'
    $cleClient = Join-Path $cles 'client-cle.pem'
    $null = Commande @('req','-x509','-newkey','rsa:2048','-keyout',$cleClient,'-out',$certificat,'-days','1','-nodes','-subj','/CN=ClientEssai') $openssl
    $null = Commande @('essai-service','installer')
    $installe = $true
    Attendre { (Get-Etat).moteur.etat -eq 'pret' } 120
    $base = (Get-Content -LiteralPath (Join-Path $racine 'ports.json') -Raw | ConvertFrom-Json).base
    $port = $base - 3
    $adresse = "127.0.0.1:$port"
    $service = Get-CimInstance Win32_Service -Filter "Name='AccioPCEssai'"
    $processus = Get-Process -Id $service.ProcessId
    Point 'Service exécuté en session 0' ($processus.SessionId -eq 0)
    $certificatPc = Join-Path $config 'certificat.pem'
    $empreinteAvant = (Get-FileHash -LiteralPath $certificatPc -Algorithm SHA256).Hash

    # Ancienne installation : sa clé en clair doit migrer au prochain démarrage.
    Stop-Service AccioPCEssai
    (Get-Service AccioPCEssai).WaitForStatus('Stopped', [timespan]::FromSeconds(60))
    Add-Type -AssemblyName System.Security
    $cleChiffree = Join-Path $config 'cle.dpapi'
    $cleClaire = Join-Path $config 'cle.pem'
    $entropie = [Text.Encoding]::UTF8.GetBytes('Accio PC - cle du moteur')
    $clair = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($cleChiffree), $entropie, [Security.Cryptography.DataProtectionScope]::LocalMachine)
    try { [IO.File]::WriteAllBytes($cleClaire, $clair) }
    finally { [Array]::Clear($clair) }
    Remove-Item -LiteralPath $cleChiffree
    $etatChemin = Join-Path $config 'etat.json'
    $etat = @{ root = @{ uniqueid = [guid]::NewGuid().ToString(); named_devices = @() } }
    $etat.root.named_devices = @(@{ name = 'ClientEssai'; uuid = [guid]::NewGuid().ToString(); cert = [IO.File]::ReadAllText($certificat); enabled = 'true' })
    $etat | ConvertTo-Json -Depth 20 | Set-Content -LiteralPath $etatChemin -Encoding utf8
    Start-Service AccioPCEssai
    Attendre { (Get-Etat).moteur.etat -eq 'pret' } 120
    Point 'Migration : clé chiffrée, ancienne clé effacée, certificat conservé' (
        (Test-Path -LiteralPath $cleChiffree) -and -not (Test-Path -LiteralPath $cleClaire) -and
        (Get-FileHash -LiteralPath $certificatPc -Algorithm SHA256).Hash -eq $empreinteAvant)

    $regles = @(Get-NetFirewallRule -Group 'Accio PC' -ErrorAction SilentlyContinue | Where-Object {
        ($_ | Get-NetFirewallApplicationFilter).Program -eq $exe -and
        ($_ | Get-NetFirewallPortFilter).LocalPort -eq [string]$port
    })
    Point 'Règle de collage TCP base moins 3, réseau local, tous profils' ($regles.Count -eq 1 -and
        ($regles[0] | Get-NetFirewallAddressFilter).RemoteAddress -eq 'LocalSubnet' -and
        ($regles[0] | Get-NetFirewallPortFilter).Protocol -eq 'TCP' -and $regles[0].Profile -eq 'Any')

    $texte = "Essai synthétique de service`nÉté"
    $r = Invoke-AccioPC $exe @('essai-collage',$adresse,$certificatPc,$certificat,$cleClient,'coller',$texte) 20
    Point 'Collage TLS mutuel vers le presse-papiers de la session' ($r.Code -eq 0 -and (Get-Clipboard -Raw) -eq $texte.Replace("`n","`r`n"))
    $aides = @(Get-CimInstance Win32_Process -Filter "Name='accio-pc.exe'" | Where-Object { $_.ExecutablePath -eq $exe -and $_.CommandLine -match 'presse-papiers' })
    Point 'Aide du presse-papiers dans la session utilisateur' ($aides.Count -eq 1 -and $aides[0].SessionId -eq (Get-Process -Id $PID).SessionId)
    Set-Clipboard -Value 'Copie synthétique'
    $r = Invoke-AccioPC $exe @('essai-collage',$adresse,$certificatPc,$certificat,$cleClient,'copier') 20
    Point 'Copie TLS mutuel depuis la session utilisateur' ($r.Code -eq 0 -and $r.Sortie.Contains('Copie synthétique'))
    $r = Invoke-AccioPC $exe @('essai-collage',$adresse,$certificatPc,$certificat,$cleClient,'sync','2') 20
    $messages = @($r.Lignes | ForEach-Object { try { $_ | ConvertFrom-Json } catch { $null } } | Where-Object { $_ })
    Point 'ACCIO1 : bonjour, état, modes et pong par le service' ($r.Code -eq 0 -and
        @('bonjour','pc.etat','ecran.modes','pong' | Where-Object { $_ -notin $messages.type }).Count -eq 0)
    $r = Invoke-AccioPC $exe @('essai-collage',$adresse,$certificatPc,$certificat,$cleClient,'versions') 20
    Point 'ACCIO1 : versions communes, capacités absentes et message inconnu' ($r.Code -eq 0)
    if ($r.Code -ne 0) { Note $r.Sortie }
    $r = Invoke-AccioPC $exe @('essai-canal','versions') 30
    Point 'Tube : client ancien, versions communes et incompatibles, capacités et message inconnu' ($r.Code -eq 0)
    if ($r.Code -ne 0) { Note $r.Sortie }
    $journal = [IO.File]::ReadAllText((Join-Path $racine 'service.log'))
    Point 'Journal sans contenu du presse-papiers' (-not $journal.Contains('Essai synthétique') -and -not $journal.Contains('Copie synthétique'))
}
catch { $echecs++; Note "ÉCHEC $($_.Exception.Message)" }
finally {
    if ($installe) {
        $r = Invoke-AccioPC $exe @('essai-service','retirer') 90
        Point 'Retrait du service d''essai' ($r.Code -eq 0)
        Point 'Règle du collage retirée à l''arrêt' (@(Get-NetFirewallRule -Group 'Accio PC' -ErrorAction SilentlyContinue | Where-Object { ($_ | Get-NetFirewallApplicationFilter).Program -eq $exe }).Count -eq 0)
        $restes = @(Get-CimInstance Win32_Process -Filter "Name='accio-pc.exe'" | Where-Object { $_.ExecutablePath -eq $exe -and $_.ProcessId -ne $PID })
        Point 'Aucun processus du compagnon d''essai restant' ($restes.Count -eq 0)
        if (Test-Path -LiteralPath (Join-Path $racine 'service.log')) { Copy-Item -LiteralPath (Join-Path $racine 'service.log') -Destination (Join-Path $sortie "$nom-service.txt") }
        if ($r.Code -eq 0) { Retirer-DossierEssai $racine (Join-Path $env:ProgramData 'AccioPC-essai') }
    }
    Retirer-DossierEssai $cles (Join-Path $sortie "$nom-cles")
    Set-Clipboard -Value $texteAvant
    Note 'Presse-papiers remis ; clés synthétiques retirées.'
    Note "Fin : $echecs échec(s)."
}
if ($echecs) { throw "Essai du service : $echecs échec(s)." }
