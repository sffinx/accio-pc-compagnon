using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.Cryptography;
using System.Threading.Tasks;
using System.Windows.Forms;

internal sealed class Installateur : Form
{
    private readonly CheckBox accord = new CheckBox();
    private readonly Button installer = new Button();
    private readonly Button retirer = new Button();
    private readonly Label etat = new Label();
    private bool occupe;

    [STAThread]
    private static void Main()
    {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        Application.Run(new Installateur());
    }

    private Installateur()
    {
        Text = "Accio PC";
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        StartPosition = FormStartPosition.CenterScreen;
        AutoScaleMode = AutoScaleMode.Dpi;
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        ClientSize = new Size(540, 338);
        BackColor = Color.FromArgb(15, 21, 18);
        ForeColor = Color.White;
        Font = new Font("Segoe UI", 10);
        var titre = new Label { Text = "Accio PC", Font = new Font(Font.FontFamily, 23), AutoSize = true, Left = 24, Top = 18 };
        var texte = new Label { Text = "L’écran virtuel utilise le certificat de test Accio PC. Son approbation autorise Windows à faire confiance aux logiciels signés avec ce certificat sur tout le PC.", Left = 26, Top = 80, Width = 485, Height = 68 };
        var empreinte = new TextBox { Text = Parametres.Certificat, AccessibleName = "Empreinte SHA-256 du certificat", ReadOnly = true, BorderStyle = BorderStyle.None, BackColor = BackColor, ForeColor = Color.LightGray, Left = 27, Top = 153, Width = 485, Font = new Font("Consolas", 9) };
        accord.Text = "J’approuve ce certificat pour installer le pilote AccioVDD.";
        accord.SetBounds(26, 184, 490, 38);
        accord.CheckedChanged += delegate { installer.Enabled = accord.Checked && !occupe; };
        installer.Text = "Installer";
        installer.SetBounds(26, 233, 142, 41);
        installer.FlatStyle = FlatStyle.Flat;
        installer.BackColor = Color.FromArgb(31, 101, 73);
        installer.Enabled = false;
        retirer.Text = "Désinstaller";
        retirer.SetBounds(183, 233, 142, 41);
        retirer.FlatStyle = FlatStyle.Flat;
        etat.SetBounds(26, 288, 490, 38);
        installer.Click += async delegate { await Executer(true); };
        retirer.Click += async delegate {
            if (MessageBox.Show(this, "Retirer le socle Accio PC de ce PC ? Les données sont conservées.", Text,
                MessageBoxButtons.YesNo, MessageBoxIcon.Question) == DialogResult.Yes) await Executer(false);
        };
        FormClosing += delegate(object sender, FormClosingEventArgs e) { e.Cancel = occupe; };
        Controls.AddRange(new Control[] { titre, texte, empreinte, accord, installer, retirer, etat });
    }

    private async Task Executer(bool pose)
    {
        if (occupe || (pose && !accord.Checked)) return;
        occupe = true;
        accord.Enabled = installer.Enabled = retirer.Enabled = false;
        etat.Text = pose ? "Installation en cours…" : "Désinstallation en cours…";
        try {
            await Task.Run(delegate { TraiterPaquet(pose); });
            etat.Text = pose ? "Socle installé." : "Socle désinstallé.";
        } catch (Exception e) {
            etat.Text = pose ? "Installation interrompue." : "Désinstallation interrompue.";
            MessageBox.Show(this, e.Message, Text, MessageBoxButtons.OK, MessageBoxIcon.Error);
        } finally {
            occupe = false;
            accord.Enabled = retirer.Enabled = true;
            installer.Enabled = accord.Checked;
        }
    }

    private static void TraiterPaquet(bool pose)
    {
        // Program Files empêche un autre compte ordinaire de substituer un fichier avant son exécution.
        string dossier = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "AccioPC-" + Guid.NewGuid().ToString("N"));
        if (Directory.Exists(dossier)) throw new IOException("Dossier de préparation déjà présent.");
        Directory.CreateDirectory(dossier);
        try {
            using (Stream flux = Assembly.GetExecutingAssembly().GetManifestResourceStream("Paquet"))
            using (var zip = new ZipArchive(flux, ZipArchiveMode.Read)) {
                foreach (var entree in zip.Entries) {
                    string chemin = Path.GetFullPath(Path.Combine(dossier, entree.FullName));
                    if (!chemin.StartsWith(dossier + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
                        throw new InvalidDataException("Chemin de paquet invalide.");
                    Directory.CreateDirectory(Path.GetDirectoryName(chemin));
                    using (var destination = new FileStream(chemin, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    using (var source = entree.Open()) { source.CopyTo(destination); }
                }
            }
            string cli = Path.Combine(dossier, "accio-pc.exe");
            using (var sha = SHA256.Create())
            using (var fichier = File.OpenRead(cli)) {
                if (BitConverter.ToString(sha.ComputeHash(fichier)).Replace("-", "") != Parametres.Compagnon)
                    throw new InvalidDataException("Empreinte du compagnon incorrecte.");
            }
            Lancer(cli, "verifier-paquet \"" + dossier + "\"");
            Lancer(cli, pose ? "socle installer \"" + dossier + "\" --approuver-certificat-ecran " + Parametres.Certificat : "socle retirer");
        } finally {
            Directory.Delete(dossier, true);
        }
    }

    private static void Lancer(string cli, string arguments)
    {
        var info = new ProcessStartInfo(cli, arguments) {
            WorkingDirectory = Path.GetDirectoryName(cli), UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardError = true, StandardErrorEncoding = System.Text.Encoding.UTF8
        };
        using (var p = Process.Start(info)) {
            string erreur = p.StandardError.ReadToEnd();
            p.WaitForExit();
            if (p.ExitCode != 0) throw new InvalidOperationException(String.IsNullOrWhiteSpace(erreur) ? "Opération Windows en échec." : erreur.Trim());
        }
    }
}
