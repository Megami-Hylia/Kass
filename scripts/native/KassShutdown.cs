using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

public static class KassShutdown
{
    private static bool endingSession;
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetProcessShutdownParameters(uint level, uint flags);

    public static void Initialize()
    {
        // Close before the Python/PostgreSQL processes Windows terminates at default priority.
        SetProcessShutdownParameters(0x3ff, 0);
    }

    public static bool TrySystemClose(FormClosingEventArgs e)
    {
        if (e.CloseReason != CloseReason.WindowsShutDown) return false;
        endingSession = true;
        e.Cancel = false;
        string root = Path.GetDirectoryName(typeof(KassShutdown).Assembly.Location);
        try
        {
            string script = Path.Combine(root, "scripts", "stop.ps1");
            ProcessStartInfo info = new ProcessStartInfo(
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System), "WindowsPowerShell", "v1.0", "powershell.exe"),
                "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"" + script + "\" -WindowsShutdown");
            info.UseShellExecute = false;
            info.CreateNoWindow = true;
            info.WindowStyle = ProcessWindowStyle.Hidden;
            using (Process process = Process.Start(info))
            {
                // Windows grants a short shutdown window; never cancel shutdown or wait indefinitely.
                if (!process.WaitForExit(3500)) Log(root, "Arresto Windows: tempo massimo raggiunto; il sistema completa la chiusura.");
                else if (process.ExitCode != 0) Log(root, "Arresto Windows: servizi gia terminati o arresto incompleto.");
            }
        }
        catch (Exception ex) { Log(root, "Arresto Windows: " + ex.Message); }
        return true;
    }

    public static DialogResult ShowCloseError(string text, string caption, MessageBoxButtons buttons, MessageBoxIcon icon)
    {
        if (endingSession || Environment.HasShutdownStarted) return DialogResult.OK;
        return MessageBox.Show(text, caption, buttons, icon);
    }

    private static void Log(string root, string message)
    {
        try { File.AppendAllText(Path.Combine(root, ".local", "logs", "desktop-shutdown.log"), DateTime.UtcNow.ToString("o") + " " + message + Environment.NewLine); }
        catch { }
    }
}
