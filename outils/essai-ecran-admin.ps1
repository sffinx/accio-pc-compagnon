# Essai de l'écran virtuel sur le PC de développement (droits d'administrateur, une seule UAC).
#
# Avant, sans droits d'administrateur :
#   cargo build
#   MSBuild 64 bits : pilote/ecran-virtuel/AccioVDD.vcxproj, Release x64 (voir son LISEZMOI.md)
#
# Puis, élevé :
#   pwsh -File outils/essai-ecran-admin.ps1 [-Largeur 2796 -Hauteur 1290 -Frequence 120] [-Cycles 2]
#
# Ce qu'il fait :
#   - signe le pilote avec un certificat de développement d'un jour (magasins Root et
#     TrustedPublisher de la machine le temps de l'essai) ;
#   - installe, affiche puis masque l'écran `-Cycles` fois, chaque étape chronométrée ;
#   - relève les événements 10110, 10111, 10120 de Windows (hôte du pilote bloqué puis tué) ;
#   - retire le pilote, ses réglages et le certificat, et vérifie qu'il ne reste rien.
# Rapport : %LOCALAPPDATA%\AccioPC-dev\essais\essai-ecran-<date>.txt, avec le journal détaillé du
# pilote à côté (-pilote.txt).

#Requires -RunAsAdministrator
[CmdletBinding()]
param(
    [int] $Largeur = 1920,
    [int] $Hauteur = 1080,
    [int] $Frequence = 60,
    [ValidateRange(1, 10)] [int] $Cycles = 2
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$depot = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $depot 'target\debug\accio-pc.exe'
$paquet = Join-Path $depot 'pilote\ecran-virtuel\x64\Release\AccioVDD'
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe'
$reglages = Join-Path $env:ProgramData 'Accio PC\EcranVirtuel'
$sortieEssais = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-ecran-{0:yyyy-MM-dd-HHmmss}' -f (Get-Date)
$rapport = Join-Path $sortieEssais "$nom.txt"

foreach ($requis in $exe, (Join-Path $paquet 'AccioVDD.dll'), (Join-Path $paquet 'AccioVDD.inf'), (Join-Path $paquet 'acciovdd.cat'), $kits) {
    if (-not (Test-Path $requis)) { throw "Absent : $requis (compiler d'abord, voir l'en-tête de ce script)" }
}
New-Item -ItemType Directory -Force $sortieEssais | Out-Null
Set-Content -Path $rapport -Value '' -Encoding utf8
function Write-Note([string] $texte) {
    $ligne = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $texte
    Add-Content -Path $rapport -Value $ligne -Encoding utf8
    Write-Output $ligne
}
function Measure-Etape([string] $etape, [string[]] $arguments) {
    $t = Get-Date
    $sortie = & $exe @arguments 2>&1
    Write-Note ('{0} : {1} (code {2}, {3:N1} s)' -f $etape, ($sortie -join ' '), $LASTEXITCODE, ((Get-Date) - $t).TotalSeconds)
}
# Écran virtuel encore branché au bureau ? Un autre programme qui gère les écrans peut l'éteindre :
# le masquage ne serait alors pas essayé sur un écran affiché.
function Test-Branche {
    [bool](& $exe essai-ecran lister 2>$null | Where-Object { $_ -match '\|\s*Root\\AccioVDD\s*\|\s*branché\s*$' })
}

$debut = Get-Date
$cert = $null
$cer = Join-Path $sortieEssais "$nom.cer"
try {
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Accio PC - développement' -KeyAlgorithm RSA -KeyLength 3072 `
        -CertStoreLocation Cert:\LocalMachine\My -KeyExportPolicy NonExportable -NotAfter (Get-Date).AddDays(1)
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
    Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null
    foreach ($f in 'AccioVDD.dll', 'acciovdd.cat') {
        & $kits sign /fd sha256 /sm /s My /sha1 $cert.Thumbprint (Join-Path $paquet $f) 2>&1 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Signature impossible : $f" }
    }
    Write-Note 'Pilote signé (certificat de développement d''un jour)'

    Measure-Etape 'Installation' @('essai-ecran', 'installer', (Join-Path $paquet 'AccioVDD.inf'))
    # Journal d'installation de Windows : autres périphériques que Windows a voulu redémarrer
    $setup = @(Get-Content (Join-Path $env:windir 'INF\setupapi.dev.log') -Tail 3000)
    $section = ($setup | Select-String '^>>>  \[Device Install \(UpdateDriverForPlugAndPlayDevices\) - Root\\AccioVDD\]' | Select-Object -Last 1).LineNumber
    if ($section) {
        $lignes = $setup[($section - 1)..($setup.Count - 1)]
        $fin = ($lignes | Select-String '^<<<  \[Exit status' | Select-Object -First 1).LineNumber
        if ($fin) { $lignes = $lignes[0..($fin - 1)] }
        $autres = @($lignes | Select-String 'Query-remove: (\S+)' | ForEach-Object { $_.Matches[0].Groups[1].Value })
        Write-Note "Autres périphériques redémarrés à l'installation : $(if ($autres) { $autres -join ', ' } else { 'aucun' }) ; fichiers copiés hors du magasin : $(if ($lignes -match 'Existing files modified') { 'oui' } else { 'non' })"
    } else {
        Write-Note 'Section d''installation introuvable dans setupapi.dev.log'
    }
    Write-Note "DLL copiée dans drivers\UMDF : $(Test-Path (Join-Path $env:windir 'System32\drivers\UMDF\AccioVDD.dll'))"
    for ($cycle = 1; $cycle -le $Cycles; $cycle++) {
        Measure-Etape "Afficher $cycle" @('essai-ecran', 'afficher', "$Largeur", "$Hauteur", "$Frequence", '--journal')
        if ($cycle -eq 1) {
            $ecran = @(Get-PnpDevice -Class Monitor -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -like 'DISPLAY\ACX0001\*' })
            Write-Note "Écran vu par Windows comme ACX0001 : $(if ($ecran) { 'oui' } else { 'non' })"
        }
        Start-Sleep -Seconds 3
        Write-Note "Branché juste avant le masquage $cycle : $(if (Test-Branche) { 'oui' } else { 'non, éteint par un autre programme' })"
        Measure-Etape "Masquer $cycle" @('essai-ecran', 'masquer')
    }

    # Journal du pilote, avant que le retrait ne supprime son dossier
    $journal = @(Get-ChildItem (Join-Path $reglages 'Logs') -File -ErrorAction SilentlyContinue | ForEach-Object { Get-Content $_.FullName })
    $journal | Set-Content (Join-Path $sortieEssais "$nom-pilote.txt") -Encoding utf8
    $liberes = @($journal | Select-String 'Releasing (\d+) cached Direct3DDevice' | ForEach-Object { $_.Matches[0].Groups[1].Value })
    Write-Note "Journal du pilote : $($journal.Count) lignes ; périphériques Direct3D libérés à chaque déchargement : $($liberes -join ', ')"
}
finally {
    Measure-Etape 'Retrait' @('essai-ecran', 'retirer')
    $reste = [bool](Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\AccioVDD' })
    Write-Note "Restes : périphérique $reste, clé $(Test-Path 'HKLM:\SOFTWARE\Accio PC'), dossier $(Test-Path (Join-Path $env:ProgramData 'Accio PC'))"
    if ($cert) {
        foreach ($magasin in 'Root', 'TrustedPublisher', 'My') {
            Get-ChildItem "Cert:\LocalMachine\$magasin" | Where-Object { $_.Thumbprint -eq $cert.Thumbprint } | Remove-Item
        }
    }
    Remove-Item $cer -ErrorAction SilentlyContinue
    $bloques = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; StartTime = $debut; Id = 10110, 10111, 10120 } -ErrorAction SilentlyContinue)
    Write-Note "Hôte du pilote bloqué ou tué (événements 10110, 10111, 10120) : $($bloques.Count)"
    $bloques | ForEach-Object { Write-Note ('  {0:HH:mm:ss} {1} : {2}' -f $_.TimeCreated, $_.Id, (($_.Message -split "`n")[0])) }
    Write-Note 'FIN'
}
