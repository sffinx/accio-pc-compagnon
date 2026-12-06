using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.Cryptography;
using System.Threading.Tasks;
using System.Windows.Forms;

[assembly: AssemblyCompany("Sffinx")]
[assembly: AssemblyProduct("Accio PC")]
[assembly: AssemblyTitle("Installation d’Accio PC")]

internal sealed class Installateur : Form
{
    private readonly CheckBox accord = new CheckBox();
    private readonly CheckBox politique = new CheckBox();
    private const int Pose = 10, Retrait = 11;
    private int resultat;
    private readonly Button installer = new Button();
    private readonly Button retirer = new Button();
    private readonly Label etat = new Label();
    private bool occupe;

    [STAThread]
    private static int Main(string[] args)
    {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        try {
            var identite = System.Security.Principal.WindowsIdentity.GetCurrent();
            bool admin = new System.Security.Principal.WindowsPrincipal(identite).IsInRole(System.Security.Principal.WindowsBuiltInRole.Administrator);
            if (args.Length == 1 && args[0] == "--administrer" && admin) {
                using (var form = new Installateur()) {
                    Application.Run(form);
                    return form.resultat;
                }
            }
            if (args.Length != 0 || admin) throw new InvalidOperationException("Ouvrez l’installateur normalement depuis le compte du testeur.");
            int code;
            var info = new ProcessStartInfo(Application.ExecutablePath, "--administrer") {
                UseShellExecute = true, Verb = "runas", WorkingDirectory = Environment.SystemDirectory
            };
            using (var p = Process.Start(info)) { p.WaitForExit(); code = p.ExitCode; }
            if (code == 0) return 0;
            if (code != Pose && code != Retrait) throw new InvalidOperationException("Opération administrateur interrompue.");
            try { TraiterCompte(code == Pose); }
            catch (Exception e) { throw new InvalidOperationException("La phase administrateur est terminée. Relancez l’installateur pour terminer dans ce profil.\n" + e.Message); }
            MessageBox.Show(code == Pose ? "Accio PC installé." : "Accio PC désinstallé.", "Accio PC", MessageBoxButtons.OK, MessageBoxIcon.Information);
            return 0;
        } catch (System.ComponentModel.Win32Exception e) {
            if (e.NativeErrorCode == 1223) return 1223;
            MessageBox.Show(e.Message, "Accio PC", MessageBoxButtons.OK, MessageBoxIcon.Error);
        } catch (Exception e) { MessageBox.Show(e.Message, "Accio PC", MessageBoxButtons.OK, MessageBoxIcon.Error); }
        return 1;
    }

    private static void TraiterCompte(bool pose)
    {
        string dossier = Path.Combine(Path.GetTempPath(), "AccioPC-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dossier);
        string cli = Path.Combine(dossier, "accio-pc.exe");
        try {
            ExtrairePaquet(dossier, pose ? "compte" : "retrait");
            VerifierCompagnon(cli);
            Lancer(cli, pose ? "application installer" : "application retirer");
        } finally { Directory.Delete(dossier, true); }
    }

    private Installateur()
    {
        Text = "Accio PC";
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        StartPosition = FormStartPosition.CenterScreen;
        AutoScaleMode = AutoScaleMode.Dpi;
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        ClientSize = new Size(540, 427);
        BackColor = Color.FromArgb(15, 21, 18);
        ForeColor = Color.White;
        Font = new Font("Segoe UI", 10);
        var titre = new Label { Text = "Accio PC", Font = new Font(Font.FontFamily, 23), AutoSize = true, Left = 24, Top = 18 };
        var texte = new Label { Text = "L’écran virtuel utilise le certificat de test Accio PC. Son approbation autorise Windows à faire confiance aux logiciels signés avec ce certificat sur tout le PC.", Left = 26, Top = 80, Width = 485, Height = 68 };
        var empreinte = new TextBox { Text = Parametres.Certificat, AccessibleName = "Empreinte SHA-256 du certificat", ReadOnly = true, BorderStyle = BorderStyle.None, BackColor = BackColor, ForeColor = Color.LightGray, Left = 27, Top = 153, Width = 485, Font = new Font("Consolas", 9) };
        accord.Text = "J’approuve ce certificat pour installer le pilote AccioVDD.";
        accord.SetBounds(26, 184, 490, 38);
        accord.CheckedChanged += delegate { installer.Enabled = accord.Checked && !occupe; };
        politique.Text = "Poste administré : j’autorise la politique App Control Accio sur tout le PC. Elle peut bloquer d’autres logiciels. La désinstallation la retire.";
        politique.SetBounds(26, 225, 490, 73);
        installer.Text = "Installer";
        installer.SetBounds(26, 317, 142, 41);
        installer.FlatStyle = FlatStyle.Flat;
        installer.BackColor = Color.FromArgb(31, 101, 73);
        installer.Enabled = false;
        retirer.Text = "Désinstaller";
        retirer.SetBounds(183, 317, 142, 41);
        retirer.FlatStyle = FlatStyle.Flat;
        etat.SetBounds(26, 373, 490, 38);
        installer.Click += async delegate { await Executer(true); };
        retirer.Click += async delegate {
            if (MessageBox.Show(this, "Retirer Accio PC et sa politique si elle a été installée par Accio ? Les données sont conservées.", Text,
                MessageBoxButtons.YesNo, MessageBoxIcon.Question) == DialogResult.Yes) await Executer(false);
        };
        FormClosing += delegate(object sender, FormClosingEventArgs e) { e.Cancel = occupe; };
        Controls.AddRange(new Control[] { titre, texte, empreinte, accord, politique, installer, retirer, etat });
    }

    private async Task Executer(bool pose)
    {
        if (occupe || (pose && !accord.Checked)) return;
        occupe = true;
        politique.Enabled = accord.Enabled = installer.Enabled = retirer.Enabled = false;
        etat.Text = pose ? "Installation en cours…" : "Désinstallation en cours…";
        try {
            bool appliquer = pose && politique.Checked;
            await Task.Run(delegate { TraiterPaquet(pose, appliquer); });
            resultat = pose ? Pose : Retrait;
        } catch (Exception e) {
            etat.Text = pose ? "Installation interrompue." : "Désinstallation interrompue.";
            MessageBox.Show(this, e.Message, Text, MessageBoxButtons.OK, MessageBoxIcon.Error);
        } finally {
            occupe = false;
            politique.Enabled = accord.Enabled = retirer.Enabled = true;
            installer.Enabled = accord.Checked;
            if (resultat != 0) Close();
        }
    }

    private static void TraiterPaquet(bool pose, bool appliquer)
    {
        // Program Files empêche un autre compte ordinaire de substituer un fichier avant son exécution.
        string dossier = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "AccioPC-" + Guid.NewGuid().ToString("N"));
        if (Directory.Exists(dossier)) throw new IOException("Dossier de préparation déjà présent.");
        Directory.CreateDirectory(dossier);
        try {
            ExtrairePaquet(dossier, "socle");
            TraiterSocle(dossier, pose, appliquer);
        } finally {
            Directory.Delete(dossier, true);
        }
    }

    private static void ExtrairePaquet(string dossier, string usage)
    {
            using (Stream flux = Assembly.GetExecutingAssembly().GetManifestResourceStream("Paquet"))
            using (var zip = new ZipArchive(flux, ZipArchiveMode.Read)) {
                foreach (var entree in zip.Entries) {
                    if (usage == "retrait" && entree.FullName != "accio-pc.exe") continue;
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

    private static void TraiterSocle(string dossier, bool pose, bool appliquer)
    {
            string cli = Path.Combine(dossier, "accio-pc.exe");
            VerifierCompagnon(cli);
            Lancer(cli, "verifier-paquet \"" + dossier + "\"");
            string verrou = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "AccioPC-installation.lock");
            using (var garde = new FileStream(verrou, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None, 1, FileOptions.DeleteOnClose)) {
                bool ajoutee = appliquer && Politique.Installer(dossier);
                try {
                    Lancer(cli, pose ? "socle installer \"" + dossier + "\" --approuver-certificat-ecran " + Parametres.Certificat : "socle retirer");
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
