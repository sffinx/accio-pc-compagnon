# Fonctions communes des essais élevés (droits d'administrateur).
# À inclure avec « . "$PSScriptRoot\commun-essais.ps1" ».
#
# - Signature de développement du pilote d'écran : certificat d'un jour, approuvé (Root,
#   TrustedPublisher) le temps de l'essai. Les versions publiées sont signées par SignPath.
# - Commandes du compagnon avec un délai maximal : une commande bloquée est arrêtée et notée,
#   l'essai ne reste jamais en suspens (essai du 2026-12-02 à 12:30 : masquage bloqué, essai
#   arrêté de l'extérieur avant son nettoyage).
# - Restes d'un essai précédent retirés au début de chaque essai.
# - Sélection à la souris coupée dans la console : un clic dans la fenêtre d'un essai la mettait
#   en mode « Sélection », et Windows figeait l'essai à sa ligne suivante (essais du 2026-12-02
#   à 12:30 et 16:19, titre de la fenêtre « Sélection Administrateur : … »). Lancer aussi les
#   essais élevés fenêtre cachée (Start-Process -WindowStyle Hidden).

Add-Type -Namespace AccioEssais -Name Console -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern System.IntPtr GetStdHandle(int n);
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern bool GetConsoleMode(System.IntPtr h, out uint mode);
[System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern bool SetConsoleMode(System.IntPtr h, uint mode);
'@ -ErrorAction SilentlyContinue
$entree = [AccioEssais.Console]::GetStdHandle(-10)
$mode = 0
if ([AccioEssais.Console]::GetConsoleMode($entree, [ref]$mode)) {
    # ENABLE_QUICK_EDIT_MODE (0x40) retiré, ENABLE_EXTENDED_FLAGS (0x80) pour que ce soit pris
    [void][AccioEssais.Console]::SetConsoleMode($entree, ($mode -band (-bnot 0x40)) -bor 0x80)
}

$script:SignTool = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe'
$script:SujetDev = 'CN=Accio PC - développement'

# Crée le certificat, l'approuve et signe la DLL et le catalogue du paquet. Rend le certificat.
function New-SignatureDev([string] $Paquet, [string] $Cer) {
    if (-not (Test-Path $script:SignTool)) { throw "signtool absent : $script:SignTool" }
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $script:SujetDev -KeyAlgorithm RSA -KeyLength 3072 `
        -CertStoreLocation Cert:\LocalMachine\My -KeyExportPolicy NonExportable -NotAfter (Get-Date).AddDays(1)
    Export-Certificate -Cert $cert -FilePath $Cer | Out-Null
    Import-Certificate -FilePath $Cer -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
    Import-Certificate -FilePath $Cer -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null
    foreach ($f in 'AccioVDD.dll', 'acciovdd.cat') {
        & $script:SignTool sign /fd sha256 /sm /s My /sha1 $cert.Thumbprint (Join-Path $Paquet $f) 2>&1 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Signature impossible : $f" }
    }
    $cert
}

# Retire des trois magasins le certificat donné, ou tous les certificats de développement
# d'Accio PC si aucun n'est donné. Rend le nombre retiré.
function Remove-SignatureDev($Cert, [string] $Cer) {
    $n = 0
    foreach ($magasin in 'Root', 'TrustedPublisher', 'My') {
        Get-ChildItem "Cert:\LocalMachine\$magasin" |
            Where-Object { if ($Cert) { $_.Thumbprint -eq $Cert.Thumbprint } else { $_.Subject -eq $script:SujetDev } } |
            ForEach-Object { Remove-Item $_.PSPath; $n++ }
    }
    if ($Cer) { Remove-Item $Cer -ErrorAction SilentlyContinue }
    $n
}

# Lance accio-pc avec un délai maximal. Rend { Code ; Sortie ; Lignes } ; Code vide si bloqué.
function Invoke-AccioPC([string] $Exe, [string[]] $Arguments, [int] $Secondes = 60) {
    $psi = [Diagnostics.ProcessStartInfo]::new($Exe)
    foreach ($a in $Arguments) { $psi.ArgumentList.Add($a) }
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    $psi.StandardErrorEncoding = [Text.UTF8Encoding]::new($false)
    $p = [Diagnostics.Process]::Start($psi)
    $sortie = $p.StandardOutput.ReadToEndAsync()
    $erreurs = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($Secondes * 1000)) {
        $p.Kill($true)
        return [pscustomobject]@{ Code = $null; Sortie = "bloqué, arrêté après $Secondes s" }
    }
    $p.WaitForExit()
    [pscustomobject]@{
        Code   = $p.ExitCode
        Sortie = (($sortie.Result + ' ' + $erreurs.Result).Trim() -replace '\s*\r?\n\s*', ' ')
        # Ligne par ligne, pour les commandes qui en rendent plusieurs
        Lignes = @(($sortie.Result + "`n" + $erreurs.Result) -split '\r?\n' | Where-Object { $_.Trim() })
    }
}

# Essais élevés restés figés : le processus courant et son parent sont épargnés.
# Les autres programmes du PC ne sont jamais arrêtés par cet auxiliaire.
function Stop-EssaisFiges() {
    $epargnes = @($PID, (Get-CimInstance Win32_Process -Filter "ProcessId = $PID").ParentProcessId)
    foreach ($p in Get-CimInstance Win32_Process -Filter "Name = 'pwsh.exe'") {
        if ($p.ProcessId -in $epargnes -or $p.CommandLine -notmatch '-EncodedCommand\s+(\S+)') { continue }
        $texte = try { [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($Matches[1])) } catch { '' }
        if ($texte -match 'essai-(ecran|modes)-admin\.ps1') {
            Stop-Process -Id $p.ProcessId -Force
            "Reste : essai figé arrêté (processus $($p.ProcessId), lancé le $($p.CreationDate))"
        }
    }
}

# Restes d'un essai précédent : service d'essai, pilote (journal copié avant), certificats.
# Rend les lignes à noter.
function Remove-RestesEssai([string] $Exe, [string] $Sortie, [string] $Nom) {
    $notes = @()
    if (Get-Service AccioPCEssai -ErrorAction SilentlyContinue) {
        $r = Invoke-AccioPC $Exe @('essai-service', 'retirer') 90
        $notes += "Reste : service d'essai retiré ($($r.Sortie))"
    }
    $journaux = Join-Path $env:ProgramData 'Accio PC\EcranVirtuel\Logs'
    if (Test-Path $journaux) {
        $copie = Join-Path $Sortie "$Nom-reste-pilote.txt"
        Get-ChildItem $journaux -File | Sort-Object LastWriteTime | ForEach-Object { Get-Content $_.FullName } | Set-Content $copie -Encoding utf8
        $notes += "Reste : journal du pilote copié ($copie)"
    }
    if (Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\AccioVDD' }) {
        $r = Invoke-AccioPC $Exe @('essai-ecran', 'retirer') 90
        $notes += "Reste : pilote retiré ($($r.Sortie))"
    }
    $n = Remove-SignatureDev $null $null
    if ($n) { $notes += "Reste : $n certificat(s) de développement retiré(s)" }
    $notes
}

# --- Canal de l'interface (service d'essai) ---

# Une demande au canal, par `$exe` (accio-pc.exe du script appelant) ; rend la réponse (objet) et
# le bonjour. Rien n'est noté tel quel : la réponse peut contenir le lien de connexion.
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
