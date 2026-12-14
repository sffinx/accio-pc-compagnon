using System;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;
using System.Collections.Generic;
using System.Web.Script.Serialization;
using Microsoft.Win32;

internal static class Politique
{
    internal const string Id = "{CC854D44-FDBC-46B4-8A54-84A3D42940A1}";
    private const string Recu = @"SOFTWARE\Sffinx\Accio PC\Politique";
    private static readonly string Outil = Path.Combine(Environment.SystemDirectory, "CiTool.exe");
    private static readonly string Fichier = Path.Combine(Environment.SystemDirectory, @"CodeIntegrity\CiPolicies\Active", Id + ".cip");

    // Vérification administrative sous réservation du service. Aucun accès en écriture ici.
    // 10 disponible, 11 appliquée par Accio, 12 indisponible ou gérée ailleurs.
    internal static int Etat()
    {
        if (!File.Exists(Outil)) return 12;
        string recu = LireRecu();
        bool presente, appliquee;
        Interroger(out presente, out appliquee);
        if (!presente && !File.Exists(Fichier) && recu == null) {
            object mode = Registry.GetValue(@"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\CI\Policy",
                "VerifiedAndReputablePolicyState", null);
            return Object.Equals(mode, 2) ? 10 : 12;
        }
        if (!appliquee || !File.Exists(Fichier) || recu == null || recu != Empreinte(Fichier)) return 12;
        return 11;
    }

    private static void Interroger(out bool presente, out bool appliquee)
    {
        presente = false;
        appliquee = false;
        var json = new JavaScriptSerializer().Deserialize<Dictionary<string, object>>(Installateur.Lancer(Outil, "-lp -json"));
        foreach (Dictionary<string, object> p in (System.Collections.ArrayList)json["Policies"]) {
            if (new Guid((string)p["PolicyID"]) != new Guid(Id)) continue;
            if (presente) throw new InvalidDataException("Plusieurs politiques occupent cet identifiant.");
            presente = true;
            object valeur;
            appliquee = p.TryGetValue("IsEnforced", out valeur) && Object.Equals(valeur, true)
                && p.TryGetValue("IsAuthorized", out valeur) && Object.Equals(valeur, true)
                && p.TryGetValue("IsOnDisk", out valeur) && Object.Equals(valeur, true)
                && p.TryGetValue("IsSystemPolicy", out valeur) && Object.Equals(valeur, false);
        }
    }

    private static bool Listee()
    {
        bool presente, appliquee;
        Interroger(out presente, out appliquee);
        return presente;
    }

    private static string Empreinte(string chemin)
    {
        using (var sha = SHA256.Create())
        using (var f = File.OpenRead(chemin)) return BitConverter.ToString(sha.ComputeHash(f)).Replace("-", "");
    }

    private static string LireRecu()
    {
        using (var cle = Registry.LocalMachine.OpenSubKey(Recu)) return cle == null ? null : (string)cle.GetValue("SHA256");
    }

    internal static bool Installer(string dossier)
    {
        object mode = Registry.GetValue(@"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\CI\Policy", "VerifiedAndReputablePolicyState", null);
        if (!Object.Equals(mode, 2)) throw new InvalidOperationException("Cette politique nécessite Smart App Control en mode Évaluation.");
        string chemin = Path.Combine(dossier, "Accio.cip");
        using (var source = Assembly.GetExecutingAssembly().GetManifestResourceStream("Politique"))
        using (var dest = new FileStream(chemin, FileMode.CreateNew, FileAccess.Write, FileShare.None)) source.CopyTo(dest);
        string attendu = Empreinte(chemin);
        string recu = LireRecu();
        if (Listee() || File.Exists(Fichier)) {
            if (recu != attendu || !File.Exists(Fichier) || Empreinte(Fichier) != attendu || Etat() != 11)
                throw new InvalidOperationException("Une autre politique occupe cet identifiant. Installation interrompue.");
            return false;
        }
        if (recu != null && recu != attendu) throw new InvalidOperationException("Le reçu de politique appartient à une autre version.");
        using (var cle = Registry.LocalMachine.CreateSubKey(Recu)) { cle.SetValue("SHA256", attendu); cle.Flush(); }
        try {
            Installateur.Lancer(Outil, "-up \"" + chemin + "\" -json");
            if (Etat() != 11)
                throw new InvalidOperationException("Windows n’a pas confirmé la politique Accio.");
        } catch { Retirer(); throw; }
        return true;
    }

    internal static void Retirer()
    {
        string recu = LireRecu();
        if (recu == null) return;
        if (File.Exists(Fichier) && Empreinte(Fichier) != recu)
            throw new InvalidOperationException("La politique a été modifiée par un administrateur. Elle est conservée.");
        if (Listee()) {
            if (!File.Exists(Fichier)) throw new InvalidOperationException("La politique active ne correspond plus au reçu.");
            Installateur.Lancer(Outil, "-rp " + Id + " -json");
        }
        if (Listee() || File.Exists(Fichier)) throw new InvalidOperationException("Windows conserve la politique Accio.");
        Registry.LocalMachine.DeleteSubKey(Recu);
    }
}
