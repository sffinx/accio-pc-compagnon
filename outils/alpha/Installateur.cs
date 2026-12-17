// Le programme de maintenance reste dans le profil qui a demandé l'installation.
// La partie élevée n'accepte ni chemin, ni URL, ni commande arbitraire.
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyCompany("Sffinx")]
[assembly: AssemblyProduct("Accio PC")]
[assembly: AssemblyTitle("Installation d’Accio PC")]

internal static class Installateur
{
    private const string Cle = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\Sffinx.AccioPC";
    private static readonly string Profil = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
    private static readonly string Bureau = Path.Combine(Profil, @"Accio PC - Application\Composants\accio-pc-bureau.exe");
    private static readonly string Maintenance = Path.Combine(Profil, "Accio PC - Maintenance");
    private const string Marque = "Sffinx.AccioPC.1";
    private const string Reprise = @"Software\Sffinx\Accio PC\Assistant";

    private static bool Pose(string action) { return action == "installer" || action == "installer-politique"; }
    private static bool Retrait(string action) { return action == "retirer" || action == "effacer"; }

    [STAThread]
    private static int Main(string[] args)
    {
        bool admin = new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator);
        try {
            if (admin) {
                bool nettoyer = args.Length == 3 && args[0] == "--administrer-retrait" && Retrait(args[1]);
                if (args.Length != 3 || (!nettoyer && args[0] != "--administrer") || args[2] != Parametres.Certificat ||
                    (!Pose(args[1]) && !Retrait(args[1]) && args[1] != "retablir" && args[1] != "ajouter-politique" && args[1] != "retirer-politique")) return 1;
                return Administrer(args[1], nettoyer);
            }
            if (args.Length == 1 && (args[0] == "--retablir" || args[0] == "--ajouter-politique" || args[0] == "--retirer-politique")) {
                try { return MaintenanceDepuisBureau(args[0]); }
                catch (Exception) { return 1; }
            }
            if (args.Length == 0 || (args.Length == 1 && args[0] == "--desinstaller")) {
                bool premier;
                using (var unique = new System.Threading.Mutex(false, @"Local\Sffinx.AccioPC.Assistant", out premier)) {
                    if (!premier) throw new InvalidOperationException("L’assistant Accio PC est déjà ouvert.");
                    return args.Length == 0 ? Guider(0) : OuvrirRetrait();
                }
            }
            int lanceur;
            if (args.Length == 2 && args[0] == "--retrait" && Int32.TryParse(args[1], out lanceur) && lanceur > 0)
                return Guider(lanceur);
            return 1;
        } catch (Exception e) {
            if (!admin) SignalerEchec(e);
            return 1;
        }
    }

    // Reste disponible si l’extraction ou la vérification empêche de lancer le bureau.
    // Aucun composant non vérifié n’est exécuté, aucun chemin ni message brut n’est joint.
    private static void SignalerEchec(Exception erreur)
    {
        string code = "0x" + erreur.HResult.ToString("X8");
        string cause = erreur is InvalidDataException
            ? "La vérification du fichier a échoué. Télécharge à nouveau l’installateur depuis la source officielle."
            : erreur is UnauthorizedAccessException
            ? "Windows a refusé l’accès à un fichier. Vérifie les droits de ton compte et réessaie."
            : erreur is IOException
            ? "Un fichier est inaccessible. Vérifie l’espace disponible et ferme les applications qui utilisent ce fichier."
            : "L’assistant n’a pas pu terminer l’opération. Ferme les autres fenêtres d’installation et réessaie.";
        if (MessageBox.Show(cause + "\n\nCode d’erreur : " + code + "\nEnregistrer un rapport sur ce PC ?",
            "Accio PC", MessageBoxButtons.YesNo, MessageBoxIcon.Error, MessageBoxDefaultButton.Button2) != DialogResult.Yes) return;
        using (var choix = new SaveFileDialog { Filter = "Rapport JSON|*.json", FileName = "Accio-PC-diagnostic.json" }) {
            if (choix.ShowDialog() != DialogResult.OK) return;
            try {
                Version version;
                bool connue = Version.TryParse(Parametres.Version, out version) && version.Build >= 0;
                var os = Environment.OSVersion.Version;
                long instant = (long)(DateTime.UtcNow - new DateTime(1970, 1, 1)).TotalSeconds;
                var rapport = new {
                    schema = 1, id = Guid.NewGuid().ToString("N"), plateforme = "windows",
                    cree = instant, automatique = false,
                    systeme = new[] { os.Major, os.Minor, os.Build },
                    gpu = (int?)null, ecran = (int[])null, capture = (string)null,
                    contexte = new {
                        version = connue ? new[] { version.Major, version.Minor, version.Build } : null,
                        service = false, session = false, distant = false, qualite = (int?)null,
                        mise_a_jour_obligatoire = false, mise_a_jour_auto = false,
                        evenements = new[] { new { domaine = "installation", etat = "echec", code = erreur.HResult, instant } }
                    }
                };
                string json = new System.Web.Script.Serialization.JavaScriptSerializer().Serialize(rapport);
                File.WriteAllText(choix.FileName, json, new System.Text.UTF8Encoding(false));
            } catch (Exception) {
                MessageBox.Show("Rapport non enregistré. Choisis un dossier accessible en écriture.", "Accio PC");
            }
        }
    }

    private static string Empreinte(string nom)
    {
        using (var sha = SHA256.Create())
        using (var f = File.OpenRead(nom))
            return BitConverter.ToString(sha.ComputeHash(f)).Replace("-", "");
    }

    private static string Parcours(bool retrait)
    {
        if (retrait) return "retrait";
        using (var cle = Registry.CurrentUser.OpenSubKey(Cle)) {
            if (cle == null) return "installation";
            if ((string)cle.GetValue("Proprietaire") != Marque) throw new InvalidDataException("Entrée de maintenance inconnue.");
            if (!File.Exists(Bureau)) return "reparation";
            string version = (string)cle.GetValue("DisplayVersion");
            if (new Version(version) > new Version(Parametres.Version)) return "recente";
            return version == Parametres.Version ? "reparation" : "maj";
        }
    }

    private const string Preferences = @"Software\Sffinx\Accio PC\Bureau";
    private const string Demarrage = @"Software\Microsoft\Windows\CurrentVersion\Run";

    // L’inscription est propre au compte qui a ouvert l’assistant. Une réparation ou
    // une mise à niveau ne doit jamais réactiver une entrée que le compte a retirée.
    private static void ReglerDemarrage(RegistryKey compte, bool pose)
    {
        const string nom = "Sffinx.AccioPC";
        string commande = "\"" + Bureau + "\" --notification";
        using (var lancement = compte.CreateSubKey(Demarrage))
        using (var choix = compte.CreateSubKey(Preferences)) {
            object existant = lancement.GetValue(nom, null, RegistryValueOptions.DoNotExpandEnvironmentNames);
            if (existant != null && !Object.Equals(existant, commande)) {
                if (pose) throw new InvalidDataException("Une autre entrée de démarrage existe.");
                return;
            }
            if (pose) {
                if (existant == null && Object.Equals(choix.GetValue("Demarrage", 1), 1))
                    lancement.SetValue(nom, commande, RegistryValueKind.String);
            } else {
                choix.SetValue("Demarrage", existant == null ? 0 : 1, RegistryValueKind.DWord);
                if (existant != null) lancement.DeleteValue(nom, false);
            }
        }
    }

    // Une icône masquée peut garder le fichier ouvert. Ne jamais tuer de processus,
    // arrêter le service ou fermer un autre profil pour remplacer le bureau.
    private static void FermerBureau(string chemin)
    {
        int session;
        using (var moi = Process.GetCurrentProcess()) session = moi.SessionId;
        foreach (Process processus in Process.GetProcessesByName("accio-pc-bureau")) {
            using (processus) {
                try {
                    if (processus.SessionId != session ||
                        !String.Equals(processus.MainModule.FileName, chemin, StringComparison.OrdinalIgnoreCase)) continue;
                    using (var signal = System.Threading.EventWaitHandle.OpenExisting(
                        @"Local\Sffinx.AccioPC.Bureau.Fermer." + processus.Id)) {
                        if (!signal.Set() || !processus.WaitForExit(5000))
                            throw new IOException("Ferme Accio PC avant de réessayer.");
                    }
                } catch (System.Threading.WaitHandleCannotBeOpenedException) {
                    if (!processus.HasExited) throw new IOException("Ferme Accio PC avant de réessayer.");
                } catch (InvalidOperationException) {
                    if (!processus.HasExited) throw;
                }
            }
        }
    }

    private static void Inscrire(bool pose)
    {
        string ancien = null;
        using (var cle = Registry.CurrentUser.OpenSubKey(Cle)) {
            if (cle != null) {
                if ((string)cle.GetValue("Proprietaire") != Marque) throw new InvalidDataException("Entrée de maintenance inconnue.");
                string hash = (string)cle.GetValue("Empreinte");
                if (hash == null || !System.Text.RegularExpressions.Regex.IsMatch(hash, "^[0-9A-F]{64}$"))
                    throw new InvalidDataException("Reçu de maintenance invalide.");
                ancien = Path.Combine(Maintenance, hash + ".exe");
                if (File.Exists(ancien) && Empreinte(ancien) != hash)
                    throw new InvalidDataException("Programme de maintenance modifié. Fichier conservé.");
            } else if (!pose) return;
        }
        string nouveau = null;
        if (pose) {
            Directory.CreateDirectory(Maintenance);
            if ((File.GetAttributes(Maintenance) & FileAttributes.ReparsePoint) != 0)
                throw new InvalidDataException("Dossier de maintenance indirect.");
            string source = typeof(Installateur).Assembly.Location;
            string hash = Empreinte(source);
            nouveau = Path.Combine(Maintenance, hash + ".exe");
            if (!File.Exists(nouveau)) File.Copy(source, nouveau, false);
            if (Empreinte(nouveau) != hash) throw new InvalidDataException("Programme de maintenance invalide.");
            if (ancien == null) ReglerDemarrage(Registry.CurrentUser, true);
            using (var cle = Registry.CurrentUser.CreateSubKey(Cle)) {
                cle.SetValue("Proprietaire", Marque);
                cle.SetValue("Empreinte", hash);
                cle.SetValue("DisplayName", "Accio PC");
                cle.SetValue("DisplayVersion", Parametres.Version);
                cle.SetValue("Publisher", "Sffinx");
                cle.SetValue("DisplayIcon", "\"" + nouveau + "\",0");
                cle.SetValue("UninstallString", "\"" + nouveau + "\" --desinstaller");
                cle.SetValue("NoModify", 1, RegistryValueKind.DWord);
                cle.SetValue("NoRepair", 1, RegistryValueKind.DWord);
            }
        }
        if (ancien != null && nouveau != ancien && File.Exists(ancien)) File.Delete(ancien);
        if (!pose) {
            ReglerDemarrage(Registry.CurrentUser, false);
            Registry.CurrentUser.DeleteSubKey(Cle, false);
            if (Directory.Exists(Maintenance) && Directory.GetFileSystemEntries(Maintenance).Length == 0)
                Directory.Delete(Maintenance, false);
        }
    }

    // La copie permet de retirer l’EXE inscrit dans Paramètres. Le lanceur garde
    // son fichier ouvert pendant le choix et le supprime après toute annulation.
    private static int OuvrirRetrait()
    {
        string copie = Path.Combine(Path.GetTempPath(), "AccioPC-" + Guid.NewGuid().ToString("N") + ".exe");
        string hash = Empreinte(Application.ExecutablePath);
        bool supprimerCopie = true;
        File.Copy(Application.ExecutablePath, copie, false);
        try {
            using (var lecture = File.OpenRead(copie))
            using (var moi = Process.GetCurrentProcess()) {
                if (Empreinte(copie) != hash)
                    throw new InvalidDataException("La copie de maintenance est endommagée.");
                var lancement = new ProcessStartInfo(copie, "--retrait " + moi.Id) {
                    UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true,
                    WorkingDirectory = Path.GetTempPath()
                };
                using (var assistant = Process.Start(lancement)) {
                    if (assistant.StandardOutput.ReadLine() == "socle-retire") {
                        supprimerCopie = false;
                        return 0;
                    }
                    assistant.WaitForExit();
                    return assistant.ExitCode;
                }
            }
        } finally {
            if (supprimerCopie && File.Exists(copie) && (File.GetAttributes(copie) & FileAttributes.ReparsePoint) == 0 &&
                Empreinte(copie) == hash) File.Delete(copie);
        }
    }

    // Le seul chemin de nettoyage enregistré par Windows se trouve directement
    // sous Program Files, jamais dans le profil fourni par un utilisateur.
    [System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, SetLastError = true)]
    private static extern bool MoveFileEx(string source, string destination, uint options);

    private static string CheminFinRetrait()
    {
        const string prefixe = "AccioPC-";
        string nom = Path.GetFileNameWithoutExtension(Application.ExecutablePath);
        Guid serie;
        if (!nom.StartsWith(prefixe, StringComparison.Ordinal) ||
            !Guid.TryParseExact(nom.Substring(prefixe.Length), "N", out serie))
            throw new InvalidDataException("Identifiant de retrait incorrect.");
        return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
            "AccioPC-Fin-" + serie.ToString("N") + ".exe");
    }

    private static void PreparerFinRetrait()
    {
        const uint auRedemarrage = 4;
        string chemin = CheminFinRetrait();
        using (var source = Assembly.GetExecutingAssembly().GetManifestResourceStream("FinRetrait")) {
            if (source == null) throw new InvalidDataException("Composant de retrait absent.");
            using (var fichier = new FileStream(chemin, FileMode.CreateNew, FileAccess.Write, FileShare.None)) {
                source.CopyTo(fichier);
            }
        }
        try {
            if (Empreinte(chemin) != Parametres.FinRetrait)
                throw new InvalidDataException("Composant de retrait incorrect.");
            if (!MoveFileEx(chemin, null, auRedemarrage))
                throw new Win32Exception(System.Runtime.InteropServices.Marshal.GetLastWin32Error());
        } catch {
            File.Delete(chemin);
            throw;
        }
    }

    private static void ConfierFinRetrait()
    {
        string chemin = CheminFinRetrait();
        using (var lecture = File.OpenRead(chemin))
        using (var moi = Process.GetCurrentProcess()) {
            if (Empreinte(chemin) != Parametres.FinRetrait)
                throw new InvalidDataException("Composant de retrait modifié.");
            var info = new ProcessStartInfo(chemin, moi.Id.ToString(System.Globalization.CultureInfo.InvariantCulture)) {
                UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true,
                WorkingDirectory = Environment.SystemDirectory
            };
            using (var fin = Process.Start(info)) {
                if (fin.StandardOutput.ReadLine() != Empreinte(Application.ExecutablePath))
                    throw new IOException("La fermeture de l’assistant n’a pas pu être préparée.");
            }
        }
    }

    private static void LibererLanceur(int id)
    {
        using (var lanceur = Process.GetProcessById(id)) {
            ConfierFinRetrait();
            Console.Out.WriteLine("socle-retire");
            Console.Out.Flush();
            if (!lanceur.WaitForExit(5000)) throw new IOException("Le lanceur de maintenance est encore ouvert.");
        }
    }

    private static string EspaceManquant()
    {
        string volume = Path.GetPathRoot(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles));
        long libre = new DriveInfo(volume).AvailableFreeSpace;
        return libre < Parametres.Taille ? "disque " + volume.TrimEnd('\\') + " " + libre : null;
    }

    private static int Guider(int lanceur)
    {
        bool retrait = lanceur != 0;
        string dossier = Path.Combine(Path.GetTempPath(), "AccioPC-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dossier);
        try {
            ExtrairePaquet(dossier, "compte");
            string cli = Path.Combine(dossier, "accio-pc.exe");
            string ui = Path.Combine(dossier, "accio-pc-bureau.exe");
            VerifierCompagnon(cli);
            if (Empreinte(ui) != Parametres.Interface) throw new InvalidDataException("Interface du paquet endommagée.");
            string mode = Parcours(retrait);
            string installee = Registry.GetValue(@"HKEY_CURRENT_USER\" + Cle, "DisplayVersion", null) as string;
            Version ancienne;
            if (!Version.TryParse(installee, out ancienne)) installee = "-";
            else installee = ancienne.ToString();
            string attendu = Parametres.Interface;
            if (!retrait && mode != "installation" && File.Exists(Bureau)) {
                // Le reçu de maintenance peut dater d’avant une mise à jour par le service.
                string recent = Lancer(cli, "application comparer").Trim();
                if (recent.Length != 0) {
                    if (!System.Text.RegularExpressions.Regex.IsMatch(recent, "^[0-9A-F]{64}$"))
                        throw new InvalidDataException("Empreinte du bureau invalide.");
                    attendu = recent;
                    mode = "recente";
                } else if (mode == "recente") {
                    throw new InvalidDataException("La version du bureau ne correspond pas au reçu.");
                }
            }
            bool politique = mode == "installation" && Object.Equals(2, Registry.GetValue(
                @"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\CI\Policy","VerifiedAndReputablePolicyState",null));
            var info = new ProcessStartInfo(ui, "--assistant " + mode + " " + Parametres.Taille + (politique ? " oui " : " non ") + Parametres.Version + " " + installee) {
                WorkingDirectory = dossier, UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardInput = true, RedirectStandardOutput = true, StandardOutputEncoding = System.Text.Encoding.UTF8
            };
            using (var p = Process.Start(info)) {
                bool termine = false, socleTermine = false, effacer = false;
                string marqueur = Parametres.Compagnon + (retrait ? "-retrait" : "-pose");
                bool interrompu, garder = false, redemarrageRequis = false;
                using (var cle = Registry.CurrentUser.OpenSubKey(Reprise)) {
                    interrompu = cle != null && (string)cle.GetValue("Paquet") == marqueur;
                    // Une indication de reprise ne déclenche jamais une opération.
                    // En cas d’ancien reçu incomplet, reproposer de conserver les appareils.
                    if (interrompu && retrait) garder = !Object.Equals(0, cle.GetValue("Garder"));
                }
                p.StandardInput.AutoFlush = true;
                bool compatible = true;
                if (!retrait && mode != "recente") {
                    string arch = Environment.GetEnvironmentVariable("PROCESSOR_ARCHITEW6432");
                    string espace = EspaceManquant();
                    if (String.Equals(arch, "ARM64", StringComparison.OrdinalIgnoreCase)) {
                        p.StandardInput.WriteLine("processeur"); compatible = false;
                    } else if (Object.Equals(1, Registry.GetValue(@"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\CI\Policy", "SkuPolicyRequired", null))) {
                        p.StandardInput.WriteLine("mode-s"); compatible = false;
                    } else if (Registry.GetValue(@"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired", "", "") != null) {
                        redemarrageRequis = true;
                        p.StandardInput.WriteLine("redemarrage-windows"); compatible = false;
                    } else if (espace != null) p.StandardInput.WriteLine(espace);
                    else if (interrompu) p.StandardInput.WriteLine("reprise");
                } else if (interrompu && retrait) p.StandardInput.WriteLine(garder ? "reprise-garder" : "reprise");
                string ordre;
                while ((ordre = p.StandardOutput.ReadLine()) != null) {
                    if (ordre == "fermer") break;
                    if (ordre == "verifier-disque" && compatible && !retrait) {
                        p.StandardInput.WriteLine(EspaceManquant() ?? (interrompu ? "reprise" : "disque-ok"));
                        continue;
                    }
                    if (ordre == "redemarrer" && redemarrageRequis) {
                        if (Process.GetProcessesByName("punktfunk-capture-worker").Length != 0) {
                            MessageBox.Show("Une session est en cours. Redémarre le PC après sa fermeture.", "Accio PC");
                            break;
                        }
                        Process.Start(new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "shutdown.exe"), "/r /t 0") {
                            UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = Environment.SystemDirectory
                        });
                        break;
                    }
                    if (mode == "recente" && ordre != "ouvrir") throw new InvalidDataException("Une version plus récente est installée.");
                    if (!compatible) throw new InvalidOperationException("Configuration non compatible.");
                    if (!retrait && ((ordre == "ouvrir" && (termine || mode == "reparation" || mode == "recente")) ||
                                     (ordre == "associer" && termine))) {
                        using (var lecture = File.OpenRead(Bureau)) {
                            if (Empreinte(Bureau) != attendu) throw new InvalidDataException("Interface installée différente du paquet.");
                            Process.Start(new ProcessStartInfo(Bureau, ordre == "associer" ? "--associer" : "") {
                                WorkingDirectory = Path.GetDirectoryName(Bureau), UseShellExecute = false, CreateNoWindow = true
                            });
                        }
                        break;
                    }
                    if (socleTermine) {
                        if (ordre != "reprendre-profil" || termine) throw new InvalidDataException("Reprise inattendue.");
                    } else {
                        if (termine || (retrait ? !Retrait(ordre) : !Pose(ordre)) ||
                            (ordre == "installer-politique" && !politique)) throw new InvalidDataException("Opération inattendue.");
                        if (Process.GetProcessesByName("punktfunk-capture-worker").Length != 0) {
                            p.StandardInput.WriteLine("session"); continue;
                        }
                        // Cette indication du profil ne donne aucun droit au prochain lancement.
                        if (!retrait) {
                            string manque = EspaceManquant();
                            if (manque != null) { p.StandardInput.WriteLine(manque); continue; }
                        }
                        using (var cle = Registry.CurrentUser.CreateSubKey(Reprise)) {
                            if (retrait) cle.SetValue("Garder", ordre == "retirer" ? 1 : 0, RegistryValueKind.DWord);
                            cle.SetValue("Paquet", marqueur);
                            cle.Flush();
                        }
                        int code;
                        try {
                            string commande = retrait ? "--administrer-retrait " : "--administrer ";
                            var elevation = new ProcessStartInfo(Application.ExecutablePath, commande + ordre + " " + Parametres.Certificat) {
                                UseShellExecute = true, Verb = "runas", WorkingDirectory = Environment.SystemDirectory,
                                WindowStyle = ProcessWindowStyle.Hidden
                            };
                            using (var aide = Process.Start(elevation)) {
                                p.StandardInput.WriteLine("socle");
                                aide.WaitForExit(); code = aide.ExitCode;
                            }
                        } catch (Win32Exception ex) {
                            if (ex.NativeErrorCode != 1223) throw;
                            if (!interrompu) Registry.CurrentUser.DeleteSubKey(Reprise, false);
                            p.StandardInput.WriteLine("refus"); continue;
                        }
                        redemarrageRequis = code == 5;
                        if (code != 0) {
                            p.StandardInput.WriteLine(code == 2 ? "session" : code == 3 ? "paquet" : code == 4 ? "profil-incompatible" : code == 5 ? "redemarrage" : code == 6 ? "pilote-refuse" : code == 7 ? "maintenance" : "echec-" + unchecked((uint)code).ToString("X8"));
                            continue;
                        }
                        if (retrait) LibererLanceur(lanceur);
                        effacer = ordre == "effacer";
                        socleTermine = true;
                    }
                    p.StandardInput.WriteLine("profil");
                    try {
                        FermerBureau(Bureau);
                        Lancer(cli, retrait ? "application retirer" : "application installer");
                        Inscrire(!retrait);
                        if (retrait && effacer)
                            Registry.CurrentUser.DeleteSubKey(Preferences, false);
                        Registry.CurrentUser.DeleteSubKey(Reprise, false);
                        termine = true;
                        p.StandardInput.WriteLine("termine");
                    } catch (Exception) { p.StandardInput.WriteLine("profil-incomplet"); }
                }
                p.StandardInput.Close();
                p.WaitForExit();
                if (p.ExitCode != 0) throw new InvalidOperationException("L’interface n’a pas pu démarrer.");
                return 0;
            }
        } finally { Directory.Delete(dossier, true); }
    }

    // Le bureau n’effectue aucune opération système. La copie de maintenance
    // relit le reçu machine et Windows avant de proposer une élévation.
    private static int MaintenanceDepuisBureau(string option)
    {
        string ordre;
        switch (option) {
            case "--retablir": ordre = "retablir"; break;
            case "--ajouter-politique": ordre = "ajouter-politique"; break;
            case "--retirer-politique": ordre = "retirer-politique"; break;
            default: return 1;
        }
        try {
            var elevation = new ProcessStartInfo(Application.ExecutablePath, "--administrer " + ordre + " " + Parametres.Certificat) {
                UseShellExecute = true, Verb = "runas", WorkingDirectory = Environment.SystemDirectory,
                WindowStyle = ProcessWindowStyle.Hidden
            };
            using (var aide = Process.Start(elevation)) {
                aide.WaitForExit();
                if (aide.ExitCode != 0) return aide.ExitCode;
            }
        } catch (Win32Exception ex) {
            if (ex.NativeErrorCode == 1223) return 2;
            throw;
        }
        return 0;
    }

    private static void ModifierPolitique(string dossier, bool ajouter)
    {
        string cli = Path.Combine(dossier, "accio-pc.exe");
        VerifierCompagnon(cli);
        var info = new ProcessStartInfo(cli, "socle reserver-politique \"" + dossier + "\"") {
            WorkingDirectory = dossier, UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
            StandardErrorEncoding = System.Text.Encoding.UTF8
        };
        using (var garde = Process.Start(info)) {
            var erreur = garde.StandardError.ReadToEndAsync();
            try {
                if (garde.StandardOutput.ReadLine() != "OK" || garde.HasExited)
                    throw new InvalidOperationException(erreur.GetAwaiter().GetResult());
                if (Politique.Etat() != (ajouter ? 10 : 11))
                    throw new InvalidOperationException("La politique de ce PC a changé.");
                if (ajouter) Politique.Installer(dossier);
                else Politique.Retirer();
            } finally {
                garde.StandardInput.Close();
                garde.WaitForExit();
            }
            if (garde.ExitCode != 0) throw new InvalidOperationException("La réservation a été interrompue.");
        }
    }

    private static int Administrer(string ordre, bool nettoyer)
    {
        string dossier = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "AccioPC-" + Guid.NewGuid().ToString("N"));
        if (Directory.Exists(dossier)) throw new IOException("Dossier de préparation déjà présent.");
        Directory.CreateDirectory(dossier);
        try {
            ExtrairePaquet(dossier, "socle");
            if (Process.GetProcessesByName("punktfunk-capture-worker").Length != 0) return 2;
            if (ordre == "retablir") {
                string cli = Path.Combine(dossier, "accio-pc.exe");
                VerifierCompagnon(cli);
                Lancer(cli, "socle retablir");
                return 0;
            }
            if (ordre == "ajouter-politique" || ordre == "retirer-politique") {
                ModifierPolitique(dossier, ordre == "ajouter-politique");
                return 0;
            }
            if (nettoyer) PreparerFinRetrait();
            try {
                TraiterSocle(dossier, Pose(ordre), ordre == "installer-politique", ordre == "effacer");
            } catch {
                if (nettoyer) File.Delete(CheminFinRetrait());
                throw;
            }
            return 0;
        } catch (InvalidDataException) { return 3; }
        catch (IOException e) { return e.HResult; }
        catch (UnauthorizedAccessException e) { return e.HResult; }
        catch (InvalidOperationException ex) {
            if (ex.Message.IndexOf("0xC0000428", StringComparison.OrdinalIgnoreCase) >= 0) return 6;
            if (ex.Message.IndexOf("Redémarrez le PC", StringComparison.OrdinalIgnoreCase) >= 0 ||
                ex.Message.IndexOf("demande un redémarrage", StringComparison.OrdinalIgnoreCase) >= 0) return 5;
            if (ex.Message.IndexOf("diffusion en cours", StringComparison.OrdinalIgnoreCase) >= 0) return 2;
            if (ex.Message.IndexOf("Reprise du profil impossible", StringComparison.OrdinalIgnoreCase) >= 0) return 4;
            if (ex.Message.IndexOf("Maintenance déjà en cours", StringComparison.OrdinalIgnoreCase) >= 0) return 7;
            return 1;
        } finally { Directory.Delete(dossier, true); }
    }

    private static void ExtrairePaquet(string dossier, string usage)
    {
            using (Stream flux = Assembly.GetExecutingAssembly().GetManifestResourceStream("Paquet"))
            using (var zip = new ZipArchive(flux, ZipArchiveMode.Read)) {
                foreach (var entree in zip.Entries) {
                    if (usage == "compte" && entree.FullName.StartsWith("pilotes/", StringComparison.OrdinalIgnoreCase)) continue;
                    string chemin = Path.GetFullPath(Path.Combine(dossier, entree.FullName));
                    if (!chemin.StartsWith(dossier + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
                        throw new InvalidDataException("Chemin de paquet invalide.");
                    Directory.CreateDirectory(Path.GetDirectoryName(chemin));
                    using (var destination = new FileStream(chemin, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    using (var source = entree.Open()) { source.CopyTo(destination); }
                }
            }
    }

    private static void TraiterSocle(string dossier, bool pose, bool appliquer, bool supprimer)
    {
            string cli = Path.Combine(dossier, "accio-pc.exe");
            VerifierCompagnon(cli);
            Lancer(cli, "verifier-paquet \"" + dossier + "\"");
            string verrou = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "AccioPC-installation.lock");
            using (var garde = new FileStream(verrou, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None, 1, FileOptions.DeleteOnClose)) {
                bool ajoutee = appliquer && Politique.Installer(dossier);
                try {
                    Lancer(cli, pose ? "socle installer \"" + dossier + "\" --approuver-certificat-ecran " + Parametres.Certificat : (supprimer ? "socle retirer --donnees" : "socle retirer"));
                } catch {
                    if (ajoutee) Politique.Retirer();
                    throw;
                }
                if (!pose) Politique.Retirer();
            }
    }

    private static void VerifierCompagnon(string cli)
    {
        using (var sha = SHA256.Create())
        using (var fichier = File.OpenRead(cli))
            if (BitConverter.ToString(sha.ComputeHash(fichier)).Replace("-", "") != Parametres.Compagnon)
                throw new InvalidDataException("Empreinte du compagnon incorrecte.");
    }

    internal static string Lancer(string cli, string arguments)
    {
        var info = new ProcessStartInfo(cli, arguments) {
            WorkingDirectory = Path.GetDirectoryName(cli), UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardOutput = true, RedirectStandardError = true, StandardErrorEncoding = System.Text.Encoding.UTF8
        };
        using (var p = Process.Start(info)) {
            var sortie = p.StandardOutput.ReadToEndAsync();
            string erreur = p.StandardError.ReadToEnd();
            p.WaitForExit();
            if (p.ExitCode != 0) throw new InvalidOperationException(String.IsNullOrWhiteSpace(erreur) ? "Opération Windows en échec." : erreur.Trim());
            return sortie.GetAwaiter().GetResult();
        }
    }
}
