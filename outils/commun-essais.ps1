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

# Essais élevés restés figés (lancés par « pwsh -EncodedCommand » avec un de ces scripts) et
# Moonlight lancés par eux : arrêtés. Le processus courant et son parent sont épargnés. Rend
# les lignes à noter.
function Stop-EssaisFiges([string] $DossierMoonlight) {
    $epargnes = @($PID, (Get-CimInstance Win32_Process -Filter "ProcessId = $PID").ParentProcessId)
    foreach ($p in Get-CimInstance Win32_Process -Filter "Name = 'pwsh.exe'") {
        if ($p.ProcessId -in $epargnes -or $p.CommandLine -notmatch '-EncodedCommand\s+(\S+)') { continue }
        $texte = try { [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($Matches[1])) } catch { '' }
        if ($texte -match 'essai-(ecran|session|service)-admin\.ps1') {
            Stop-Process -Id $p.ProcessId -Force
            "Reste : essai figé arrêté (processus $($p.ProcessId), lancé le $($p.CreationDate))"
        }
    }
    if ($DossierMoonlight) {
        $moonlight = Join-Path $DossierMoonlight 'Moonlight.exe'
        foreach ($p in Get-CimInstance Win32_Process -Filter "Name = 'Moonlight.exe'" | Where-Object { $_.ExecutablePath -eq $moonlight }) {
            Stop-Process -Id $p.ProcessId -Force
            "Reste : Moonlight arrêté (processus $($p.ProcessId))"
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

# --- Traces visibles du moteur (nom « Sunshine » jamais montré à l'utilisateur) ---

Add-Type -Namespace AccioEssais -Name Fenetres -UsingNamespace System.Text, System.Collections.Generic -MemberDefinition @'
public delegate bool Rappel(System.IntPtr h, System.IntPtr l);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool EnumWindows(Rappel f, System.IntPtr l);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)] public static extern int GetClassNameW(System.IntPtr h, StringBuilder s, int n);
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)] public static extern int GetWindowTextW(System.IntPtr h, StringBuilder s, int n);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
public static List<string> De(uint processus) {
    var l = new List<string>();
    EnumWindows((h, x) => {
        uint p; GetWindowThreadProcessId(h, out p);
        if (p == processus) {
            var c = new StringBuilder(256); GetClassNameW(h, c, 256);
            var t = new StringBuilder(256); GetWindowTextW(h, t, 256);
            l.Add(string.Format("{0} « {1} » {2}", c, t, IsWindowVisible(h) ? "visible" : "cachée"));
        }
        return true;
    }, System.IntPtr.Zero);
    return l;
}
'@ -ErrorAction SilentlyContinue

# Icônes de notification que Windows a vues (Paramètres › Barre des tâches › autres icônes) :
# une clé par programme qui en a affiché une. Rend { Cle ; Exe }.
function Get-IconesNotification {
    @(Get-ChildItem 'HKCU:\Control Panel\NotifyIconSettings' -ErrorAction SilentlyContinue | ForEach-Object {
        [pscustomobject]@{ Cle = $_.PSChildName; Exe = (Get-ItemProperty $_.PSPath).ExecutablePath }
    })
}

# Ce que l'utilisateur peut voir du moteur en marche : description et produit (Gestionnaire des
# tâches, colonnes Nom et Description), fenêtres, icône de notification, journal. `$IconesAvant` :
# Get-IconesNotification relevé avant le lancement. Rend les lignes à noter ; chaque ligne qui
# montre une trace commence par « TRACE ».
function Get-TracesMoteur([string] $ExeMoteur, [string] $JournalMoteur, [string] $SortieMoteur, $IconesAvant) {
    $notes = @()
    $infos = (Get-Item $ExeMoteur).VersionInfo
    $champs = 'FileDescription', 'ProductName', 'CompanyName', 'LegalCopyright', 'OriginalFilename', 'InternalName', 'Comments'
    $texte = ($champs | ForEach-Object { "$_ « $($infos.$_) »" }) -join ', '
    $notes += "$(if (($champs | ForEach-Object { $infos.$_ }) -match 'sunshine|lizardbyte') { 'TRACE ' })Ressources du moteur : $texte"
    foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name = '$(Split-Path $ExeMoteur -Leaf)'" | Where-Object { $_.ExecutablePath -eq $ExeMoteur })) {
        $fenetres = [AccioEssais.Fenetres]::De([uint32]$p.ProcessId)
        $nommees = @($fenetres | Where-Object { $_ -match 'sunshine' })
        $visibles = @($fenetres | Where-Object { $_ -match ' visible$' })
        $notes += "$(if ($visibles) { 'TRACE ' })Fenêtres du moteur (processus $($p.ProcessId)) : $($fenetres.Count), visibles $($visibles.Count), nommées « Sunshine » (cachées, invisibles pour l'utilisateur) $($nommees.Count)$(if ($fenetres) { ' : ' + ($fenetres -join ' | ') })"
    }
    $nouvelles = @(Get-IconesNotification | Where-Object { $_.Cle -notin $IconesAvant.Cle -and $_.Exe -match 'accio-pc-moteur|sunshine' })
    $notes += "$(if ($nouvelles) { 'TRACE ' })Nouvelles icônes de notification du moteur : $($nouvelles.Count)$(if ($nouvelles) { ' : ' + ($nouvelles.Exe -join ', ') })"
    $journal = @(Get-Content $JournalMoteur -ErrorAction SilentlyContinue)
    $icone = @($journal | Select-String 'system tray' -SimpleMatch)
    $notes += "$(if ($icone) { 'TRACE ' })Icône de notification démarrée par le moteur : $($icone.Count -gt 0)"
    $inconnus = @(Get-Content $SortieMoteur -ErrorAction SilentlyContinue | Select-String 'Unrecognized configurable option')
    $notes += "Réglages inconnus du moteur : $($inconnus.Count)$(if ($inconnus) { ' : ' + (($inconnus | ForEach-Object { $_.Line.Trim() }) -join ' | ') })"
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

# --- Gestionnaire des tâches, tel que l'utilisateur le voit ---

# Ouvre le Gestionnaire des tâches (lancé élevé, comme pour un administrateur), cherche le
# processus par son numéro, relève les noms affichés dans les onglets Processus et Détails
# (Automation UI) et fait une capture de chaque onglet (`$Capture-processus.png`,
# `-details.png`), puis le referme sur l'onglet Processus. `$Attendus` : nom attendu par onglet
# (Processus : la description du programme ; Détails : le nom du fichier). Sauté s'il est déjà
# ouvert (celui de l'utilisateur n'est pas touché). Rend les lignes à noter ; « TRACE » si un nom
# interdit apparaît ou si le nom attendu manque.
function Get-GestionnaireTaches([int] $Processus, [hashtable] $Attendus, [string] $Capture) {
    if (Get-Process Taskmgr -ErrorAction SilentlyContinue) { return @('Gestionnaire des tâches déjà ouvert : vérification sautée') }
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
    $A = [Windows.Automation.AutomationElement]
    $marcheur = [Windows.Automation.TreeWalker]::ControlViewWalker
    function Get-Noeuds($racine) {
        $file = [Collections.Generic.Queue[object]]::new(); $file.Enqueue($racine); $l = [Collections.Generic.List[object]]::new()
        while ($file.Count -and $l.Count -lt 5000) {
            $e = $file.Dequeue()
            try { $c = $e.Current; $l.Add([pscustomobject]@{ E = $e; Type = $c.ControlType.ProgrammaticName; Nom = $c.Name }) } catch { continue }
            try { $f = $marcheur.GetFirstChild($e); while ($f) { $file.Enqueue($f); $f = $marcheur.GetNextSibling($f) } } catch { }
        }
        $l
    }
    function Save-Capture($fenetre, [string] $chemin) {
        $r = $fenetre.Current.BoundingRectangle
        $image = [Drawing.Bitmap]::new([int]$r.Width, [int]$r.Height)
        $g = [Drawing.Graphics]::FromImage($image)
        $g.CopyFromScreen([int]$r.X, [int]$r.Y, 0, 0, $image.Size)
        $g.Dispose(); $image.Save($chemin); $image.Dispose()
    }
    $notes = @()
    $p = Start-Process taskmgr.exe -PassThru
    try {
        $fenetre = $null
        for ($i = 0; $i -lt 60 -and -not $fenetre; $i++) {
            Start-Sleep -Milliseconds 250
            $fenetre = $A::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, [Windows.Automation.PropertyCondition]::new($A::ProcessIdProperty, $p.Id))
        }
        if (-not $fenetre) { return @('Gestionnaire des tâches : fenêtre introuvable') }
        Start-Sleep -Seconds 2
        $noeuds = Get-Noeuds $fenetre
        $recherche = $noeuds | Where-Object Type -eq 'ControlType.Edit' | Select-Object -First 1
        if (-not $recherche) { return @('Gestionnaire des tâches : zone de recherche introuvable') }
        $recherche.E.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue("$Processus")
        foreach ($onglet in 'Processus', 'Détails') {
            $nav = Get-Noeuds $fenetre | Where-Object { $_.Type -eq 'ControlType.ListItem' -and $_.Nom -eq $onglet } | Select-Object -First 1
            if ($nav) { $nav.E.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select() }
            Start-Sleep -Seconds 3
            # Tous les éléments, quel que soit leur type (lignes de l'onglet Détails comprises)
            $vus = @(Get-Noeuds $fenetre | Where-Object Nom | ForEach-Object Nom |
                Where-Object { $_ -match 'accio|sunshine|moonlight|diffusion' } | Sort-Object -Unique)
            $interdits = @($vus | Where-Object { $_ -match 'sunshine|moonlight' })
            $fichier = "$Capture-$(if ($onglet -eq 'Processus') { 'processus' } else { 'details' }).png"
            Save-Capture $fenetre $fichier
            # La grille de l'onglet Détails n'expose pas ses lignes à Automation UI (essai du
            # 2026-12-03) : seule sa capture les montre
            $lisible = $vus -or $onglet -ne 'Détails'
            $trace = $interdits -or ($lisible -and -not ($vus -contains $Attendus[$onglet]))
            $texte = if ($vus) { ($vus | ForEach-Object { "« $_ »" }) -join ', ' } elseif ($lisible) { 'aucun nom' } else { "lignes non lisibles par Automation UI, attendu « $($Attendus[$onglet]) » : voir la capture" }
            $notes += "$(if ($trace) { 'TRACE ' })Gestionnaire des tâches, onglet $onglet, processus $Processus : $texte (capture $(Split-Path $fichier -Leaf))"
        }
        # Rendu comme trouvé : onglet Processus, recherche vide
        $nav = Get-Noeuds $fenetre | Where-Object { $_.Type -eq 'ControlType.ListItem' -and $_.Nom -eq 'Processus' } | Select-Object -First 1
        if ($nav) { $nav.E.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select() }
        $recherche.E.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue('')
    }
    catch { $notes += "Gestionnaire des tâches : vérification interrompue ($($_.Exception.Message))" }
    finally {
        Start-Sleep -Milliseconds 500
        Get-Process Taskmgr -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    }
    $notes
}
