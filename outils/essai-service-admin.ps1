# Essai du service du compagnon avec le pont réseau (droits d'administrateur, une seule UAC).
#
# Avant, sans droits d'administrateur :
#   cargo build
#   dans reseau/pont : go build -tags ts_omit_logtail -o ..\..\target\debug\accio-pc-reseau.exe
#   outils/moteur-essai.ps1 -Preparer (moteur d'essai, port 51989)
#
# Puis, élevé :
#   pwsh -File outils/essai-service-admin.ps1
#
# Ce qu'il vérifie :
#   - service installé : moteur d'essai et pont réseau lancés sous le compte système ;
#   - dossier d'état du pont : propriétaire Administrateurs, droits protégés, système et
#     administrateurs seulement ;
#   - état du pont écrit dans le journal du service ;
#   - pont tué : relancé par le service ;
#   - service retiré : moteur et pont arrêtés, service supprimé ;
#   - journal du service sans lien, adresse du réseau ni compte.
# Sans compte, le pont contacte le serveur de Tailscale pour préparer un lien de connexion et
# reste « connexion requise ». Son état est supprimé à la fin.
# Rapport : %LOCALAPPDATA%\AccioPC-dev\essais\essai-service-<date>.txt, journal du service à côté.

#Requires -RunAsAdministrator
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$depot = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $depot 'target\debug\accio-pc.exe'
$pont = Join-Path $depot 'target\debug\accio-pc-reseau.exe'
$moteur = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moteur'
$sunshine = Join-Path $moteur 'sunshine.exe'
$racine = Join-Path $env:ProgramData 'AccioPC-essai'
$etatPont = Join-Path $racine 'reseau'
$journalService = Join-Path $racine 'service.log'
$sortieEssais = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-service-{0:yyyy-MM-dd-HHmmss}' -f (Get-Date)
$rapport = Join-Path $sortieEssais "$nom.txt"

foreach ($requis in $exe, $pont, $sunshine, (Join-Path $moteur 'accio-essai.json')) {
    if (-not (Test-Path $requis)) { throw "Absent : $requis (voir l'en-tête de ce script)" }
}
New-Item -ItemType Directory -Force $sortieEssais | Out-Null
Set-Content -Path $rapport -Value '' -Encoding utf8
function Write-Note([string] $texte) {
    $ligne = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $texte
    Add-Content -Path $rapport -Value $ligne -Encoding utf8
    Write-Output $ligne
}
# Processus lancés depuis ce chemin exact
function Get-Processus([string] $chemin) {
    @(Get-CimInstance Win32_Process -Filter "Name = '$(Split-Path $chemin -Leaf)'" | Where-Object { $_.ExecutablePath -eq $chemin })
}
function Wait-Condition([scriptblock] $condition, [int] $secondes) {
    $fin = (Get-Date).AddSeconds($secondes)
    while ((Get-Date) -lt $fin) {
        if (& $condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    [bool](& $condition)
}
function Get-Sid([string] $compte) {
    ([Security.Principal.NTAccount] $compte).Translate([Security.Principal.SecurityIdentifier]).Value
}
function Write-Droits([string] $etiquette, [string] $chemin) {
    $acl = Get-Acl $chemin
    $regles = $acl.Access | ForEach-Object { '{0} {1}' -f $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value, $_.FileSystemRights }
    Write-Note "$etiquette : propriétaire $(Get-Sid $acl.Owner), protégé $($acl.AreAccessRulesProtected), droits : $($regles -join ' ; ')"
}

# Reste d'un essai précédent
if (Get-Service AccioPCEssai -ErrorAction SilentlyContinue) { & $exe essai-service retirer 2>&1 | Out-Null }
if (Test-Path $racine) { Remove-Item $racine -Recurse -Force }

try {
    $t = Get-Date
    $sortie = & $exe essai-service installer 2>&1
    Write-Note ('Installation : {0} (code {1}, {2:N1} s)' -f ($sortie -join ' '), $LASTEXITCODE, ((Get-Date) - $t).TotalSeconds)
    if ($LASTEXITCODE -ne 0) { throw 'Installation du service impossible' }

    $lances = Wait-Condition { (Get-Processus $sunshine).Count -ge 1 -and (Get-Processus $pont).Count -ge 1 } 30
    Write-Note ('Moteur et pont lancés : {0} ({1:N1} s après l''installation)' -f $lances, ((Get-Date) - $t).TotalSeconds)
    foreach ($chemin in $sunshine, $pont) {
        foreach ($p in Get-Processus $chemin) {
            $sid = (Invoke-CimMethod -InputObject $p -MethodName GetOwnerSid).Sid
            Write-Note "  $(Split-Path $chemin -Leaf) : compte $sid, session $($p.SessionId)"
        }
    }

    Write-Droits 'Dossier d''essai' $racine
    Write-Droits 'Dossier d''état du pont' $etatPont

    $publie = Wait-Condition { [bool](Get-Content $journalService -ErrorAction SilentlyContinue | Select-String 'Accès partout : ') } 30
    $dernier = Get-Content $journalService | Select-String 'Accès partout : ' | Select-Object -Last 1
    Write-Note "État du pont dans le journal : $publie ($(if ($dernier) { $dernier.Line.Substring(24) } else { 'aucun' }))"
    Write-Note "Fichiers d'état du pont : $((Get-ChildItem $etatPont -Name) -join ', ')"

    # Pont tué : le service doit le relancer
    $avant = @(Get-Processus $pont | ForEach-Object ProcessId)
    $t = Get-Date
    $avant | ForEach-Object { Stop-Process -Id $_ -Force }
    $relance = Wait-Condition { @(Get-Processus $pont | Where-Object { $_.ProcessId -notin $avant }).Count -ge 1 } 20
    Write-Note ('Pont tué puis relancé : {0} ({1:N1} s)' -f $relance, ((Get-Date) - $t).TotalSeconds)
    $republie = Wait-Condition { @(Get-Content $journalService | Select-String 'Accès partout : ').Count -ge 2 } 30
    Write-Note "État republié après la relance : $republie"
}
finally {
    $t = Get-Date
    $sortie = & $exe essai-service retirer 2>&1
    Write-Note ('Retrait : {0} (code {1}, {2:N1} s)' -f ($sortie -join ' '), $LASTEXITCODE, ((Get-Date) - $t).TotalSeconds)
    $arretes = Wait-Condition { (Get-Processus $sunshine).Count -eq 0 -and (Get-Processus $pont).Count -eq 0 } 30
    Write-Note "Moteur et pont arrêtés : $arretes ; service encore présent : $([bool](Get-Service AccioPCEssai -ErrorAction SilentlyContinue))"
    if (Test-Path $journalService) {
        $journal = @(Get-Content $journalService)
        $journal | Set-Content (Join-Path $sortieEssais "$nom-service.txt") -Encoding utf8
        $fuites = @($journal | Select-String -Pattern 'http', '100\.\d+\.\d+', 'fd7a:', '@')
        Write-Note "Journal du service : $($journal.Count) lignes ; lien, adresse ou compte : $($fuites.Count)"
    }
    if (Test-Path $racine) { Remove-Item $racine -Recurse -Force }
    Write-Note "Dossier d'essai supprimé : $(-not (Test-Path $racine))"
    Write-Note 'FIN'
}
