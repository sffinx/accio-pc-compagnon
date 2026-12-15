// Ce petit programme ne reçoit aucun chemin. Il ne fonctionne que sous le
// compte du lanceur, après un retrait consenti et le contrôle de son identité.
using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Windows.Forms;

internal static class FinRetrait
{
    private static int Main(string[] args)
    {
        try {
            int id;
            if (new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator)
                || args.Length != 1 || !Int32.TryParse(args[0], NumberStyles.None, CultureInfo.InvariantCulture, out id)
                || id <= 0) return 1;
            string nom = Path.GetFileNameWithoutExtension(Application.ExecutablePath);
            const string prefixe = "AccioPC-Fin-";
            Guid serie;
            if (!nom.StartsWith(prefixe, StringComparison.Ordinal) ||
                !Guid.TryParseExact(nom.Substring(prefixe.Length), "N", out serie)) return 1;
            string copie = Path.Combine(Path.GetTempPath(), "AccioPC-" + serie.ToString("N") + ".exe");
            using (var assistant = Process.GetProcessById(id))
            using (var moi = Process.GetCurrentProcess()) {
                if (assistant.SessionId != moi.SessionId ||
                    !String.Equals(assistant.MainModule.FileName, copie, StringComparison.OrdinalIgnoreCase) ||
                    (File.GetAttributes(copie) & FileAttributes.ReparsePoint) != 0) return 1;
                // Tant que l’assistant reste en mémoire, sa copie ne doit pas être
                // modifiée ni remplacée. Le lanceur attend ce signal avant de partir.
                using (var fichier = File.OpenRead(copie))
                using (var sha = SHA256.Create()) {
                    string empreinte = BitConverter.ToString(sha.ComputeHash(fichier)).Replace("-", "");
                    Console.Out.WriteLine(empreinte);
                    Console.Out.Flush();
                    assistant.WaitForExit();
                }
            }
            File.Delete(copie);
            return 0;
        } catch (Exception) {
            MessageBox.Show("Impossible de supprimer la copie temporaire de l’assistant.", "Accio PC",
                MessageBoxButtons.OK, MessageBoxIcon.Warning);
            return 1;
        }
    }
}
