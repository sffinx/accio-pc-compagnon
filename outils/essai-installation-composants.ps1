#Requires -Version 7.6
#Requires -RunAsAdministrator
# Essai élevé et isolé des transactions dossiers, pare-feu et service. Aucun pilote installé.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Executable,
    [Parameter(Mandatory)][string] $Moteur,
    [Parameter(Mandatory)][string] $Rapport
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
# Le tube du produit admet uniquement les clients de la console interactive.
# Une session de gestion PowerShell Direct en session 0 ne peut pas valider le moteur.
Add-Type -Namespace AccioEssai -Name ConsoleWindows -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll")]
public static extern uint WTSGetActiveConsoleSessionId();
'@
if ([Diagnostics.Process]::GetCurrentProcess().SessionId -ne [AccioEssai.ConsoleWindows]::WTSGetActiveConsoleSessionId()) {
    throw "Cet essai doit être lancé dans la session de console active pour vérifier le moteur."
}
$racine = Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) 'AccioPC-installation-essai'
if ((Get-Service -Name 'AccioPC*' -ErrorAction SilentlyContinue) -or (Test-Path -LiteralPath $racine)) {
    throw 'Service ou dossier Accio présent : essai refusé pour préserver son état.'
}
if (Get-PnpDevice -ErrorAction Stop | Where-Object { $_.HardwareID -contains 'Root\AccioVDD' }) {
    throw 'Pilote Accio présent : essai refusé pour préserver les écrans.'
}
if (Get-NetFirewallRule -DisplayName 'Accio PC - installation essai - *' -ErrorAction SilentlyContinue) {
    throw 'Règles d''un essai précédent présentes.'
}
$demarrage = [Diagnostics.ProcessStartInfo]::new()
$demarrage.FileName = (Resolve-Path -LiteralPath $Executable).Path
$demarrage.UseShellExecute = $false
$demarrage.CreateNoWindow = $true
$demarrage.RedirectStandardOutput = $true
$demarrage.RedirectStandardError = $true
$demarrage.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
$demarrage.StandardErrorEncoding = [Text.UTF8Encoding]::new($false)
$demarrage.ArgumentList.Add('essai-installation-composants')
$demarrage.ArgumentList.Add((Resolve-Path -LiteralPath $Moteur).Path)
$processus = [Diagnostics.Process]::new()
$processus.StartInfo = $demarrage
try {
    $null = $processus.Start()
    $sortie = $processus.StandardOutput.ReadToEndAsync()
    $erreur = $processus.StandardError.ReadToEndAsync()
    if (-not $processus.WaitForExit(240000)) {
        $processus.Kill($true)
        $processus.WaitForExit()
        throw 'Délai de l''essai dépassé ; vérifier les reçus de retrait.'
    }
    $code = $processus.ExitCode
    $texte = $sortie.GetAwaiter().GetResult() + $erreur.GetAwaiter().GetResult()
    [IO.File]::WriteAllText($Rapport, $texte, [Text.UTF8Encoding]::new($false))
    Write-Output $texte
    if ($code -ne 0) { throw "Essai des composants échoué : code $code." }
    if ((Get-Service -Name 'AccioPCInstallationEssai' -ErrorAction SilentlyContinue) -or
        (Test-Path -LiteralPath $racine) -or
        (Get-NetFirewallRule -DisplayName 'Accio PC - installation essai - *' -ErrorAction SilentlyContinue)) {
        throw 'Trace restante après le retrait.'
    }
    'Contrôle indépendant : aucun service, dossier ni règle de l''installation d''essai.' |
        Add-Content -LiteralPath $Rapport -Encoding utf8
}
finally { $processus.Dispose() }
