using System.IO;
using System.Windows;
using Forms = System.Windows.Forms;
namespace XeniaWorker;
public partial class App : Application
{
    FileStream? desktopLock;
    Forms.NotifyIcon? trayIcon;
    protected override void OnStartup(StartupEventArgs e)
    {
        try {
            var directory = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "XeniaWorker");
            Directory.CreateDirectory(directory);
            desktopLock = new FileStream(Path.Combine(directory, "desktop.lock"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
        } catch (Exception error) when (error is IOException or UnauthorizedAccessException) {
            MessageBox.Show("Xenia Worker or its installer is already open, or its settings directory is unavailable. Close the other app or installer and try again.", "Xenia Worker", MessageBoxButton.OK, MessageBoxImage.Information);
            Shutdown(1);
            return;
        }
        base.OnStartup(e);
        var main = new MainWindow();
        MainWindow = main;
        var panel = new TrayPanel(main);
        trayIcon = CreateTrayIcon(main, panel);
        panel.Start();
        // Why: a configured worker lives in the notification area; a new install opens its settings.
        if (!File.Exists(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "XeniaWorker", "config.json"))) main.Show();
    }

    /// Left click opens the flyout; right click gives Pause or Resume, Open controller, Settings and Quit.
    static Forms.NotifyIcon CreateTrayIcon(MainWindow main, TrayPanel panel)
    {
        var plain = (Environment.ProcessPath is { } path ? System.Drawing.Icon.ExtractAssociatedIcon(path) : null) ?? System.Drawing.SystemIcons.Application;
        var ringed = WithTerminalRing(plain);
        var icon = new Forms.NotifyIcon
        {
            Icon = plain,
            Text = "Xenia Worker",
            Visible = true,
        };
        var menu = new Forms.ContextMenuStrip();
        var pause = new Forms.ToolStripMenuItem("Pause", null, (_, _) => panel.Send(panel.State == TrayPanel.WorkerState.Paused ? "resume" : "pause"));
        var open = new Forms.ToolStripMenuItem("Open controller", null, (_, _) => panel.OpenControllerInBrowser());
        menu.Items.Add(pause);
        menu.Items.Add(open);
        menu.Items.Add(new Forms.ToolStripMenuItem("Settings…", null, (_, _) => main.ShowSettings()));
        menu.Items.Add(new Forms.ToolStripSeparator());
        menu.Items.Add(new Forms.ToolStripMenuItem("Quit Xenia Worker", null, (_, _) => main.Quit()));
        menu.Opening += (_, _) =>
        {
            pause.Text = panel.State == TrayPanel.WorkerState.Paused ? "Resume" : "Pause";
            pause.Enabled = panel.State != TrayPanel.WorkerState.NotRunning;
            open.Enabled = panel.Controller is not null;
        };
        icon.ContextMenuStrip = menu;
        icon.MouseClick += (_, args) =>
        {
            if (args.Button != Forms.MouseButtons.Left) return;
            if (panel.IsVisible) panel.Hide(); else panel.ShowNearTray();
        };
        panel.Changed += () =>
        {
            // NotifyIcon text is limited to 63 characters.
            var text = "Xenia Worker: " + panel.SummaryText;
            icon.Text = text.Length > 63 ? text[..63] : text;
            // Why: an orange ring while a remote terminal is open, so someone at this PC can see it.
            var wanted = panel.OpenTerminals > 0 ? ringed : plain;
            if (!ReferenceEquals(icon.Icon, wanted)) icon.Icon = wanted;
        };
        return icon;
    }

    /// The tray icon with an orange ring (Airframe `terminal-ring`) drawn around it.
    static System.Drawing.Icon WithTerminalRing(System.Drawing.Icon plain)
    {
        var color = (System.Windows.Media.Color)Current.FindResource("DesignTerminalRing");
        var size = Forms.SystemInformation.SmallIconSize;
        using var bitmap = new System.Drawing.Bitmap(size.Width, size.Height);
        using (var graphics = System.Drawing.Graphics.FromImage(bitmap))
        {
            graphics.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
            var inset = Math.Max(2, size.Width / 8);
            graphics.DrawIcon(plain, new System.Drawing.Rectangle(inset, inset, size.Width - 2 * inset, size.Height - 2 * inset));
            using var pen = new System.Drawing.Pen(System.Drawing.Color.FromArgb(color.A, color.R, color.G, color.B), Math.Max(2, size.Width / 10));
            var half = pen.Width / 2;
            graphics.DrawEllipse(pen, half, half, size.Width - pen.Width, size.Height - pen.Width);
        }
        // Why: Icon.FromHandle does not own the HICON; cloning gives an icon that does, so the handle is freed.
        var handle = bitmap.GetHicon();
        try { using var borrowed = System.Drawing.Icon.FromHandle(handle); return (System.Drawing.Icon)borrowed.Clone(); }
        finally { DestroyIcon(handle); }
    }

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    static extern bool DestroyIcon(IntPtr handle);

    protected override void OnExit(ExitEventArgs e)
    {
        if (trayIcon is not null) { trayIcon.Visible = false; trayIcon.Dispose(); }
        desktopLock?.Dispose();
        base.OnExit(e);
    }
}
