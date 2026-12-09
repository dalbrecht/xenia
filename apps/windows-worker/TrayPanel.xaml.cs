using System.Diagnostics;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Threading;

namespace XeniaWorker;

/// The notification-area flyout: what this PC's worker is doing, and Pause or Resume, Rescan,
/// Open controller and one Off / On / Auto control per project, over the worker's control
/// channel. Closing the app never stops a background worker; it only stops one it started.
public partial class TrayPanel : Window
{
    public enum WorkerState { NotRunning, Unreachable, Paused, Idle, Working }

    readonly MainWindow main;
    readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromSeconds(3) };
    JsonObject reply = new();
    bool refreshing;

    public WorkerState State { get; private set; } = WorkerState.NotRunning;
    public event Action? Changed;

    public TrayPanel(MainWindow main)
    {
        InitializeComponent();
        this.main = main;
        timer.Tick += (_, _) => Refresh();
    }

    public void Start() { timer.Start(); Refresh(); RefreshService(); }

    /// The installed service release, or null when the background service is not installed.
    string? serviceVersion;
    bool serviceBusy;

    async void RefreshService()
    {
        try { serviceVersion = await Task.Run(() => BackgroundService.InstalledVersion()); }
        catch (Exception) { serviceVersion = null; }
        Render();
    }

    async void OnInstallService(object sender, RoutedEventArgs e)
    {
        if (main.WorkerRunning) { ShowMessage("Stop the worker this app started first; the background worker takes over as the same machine."); return; }
        await RunService("Installing the background worker…", () =>
        {
            var version = BackgroundService.Install();
            return $"Installed {version}. The worker now runs in the background and updates itself; quitting this app no longer stops it.";
        });
        RefreshService();
        Refresh();
    }

    async void OnCheckUpdates(object sender, RoutedEventArgs e)
    {
        await RunService("Checking for updates…", BackgroundService.Update);
        RefreshService();
    }

    async Task RunService(string busyMessage, Func<string> action)
    {
        if (serviceBusy) return;
        serviceBusy = true;
        ShowMessage(busyMessage);
        Render();
        try { ShowMessage(await Task.Run(action)); }
        catch (Exception error) { ShowMessage("Could not finish: " + error.Message); }
        finally { serviceBusy = false; }
        Render();
    }

    public string SummaryText => State switch
    {
        WorkerState.NotRunning => "No worker is running on this PC",
        WorkerState.Unreachable => "Running; the controller is unreachable",
        WorkerState.Paused => "Paused: runs in progress finish, nothing new starts",
        WorkerState.Idle => "Taking work; nothing running",
        _ => $"Running {Number("running")} of {Number("capacity")}",
    };

    int Number(string key) => reply[key] is JsonValue value && value.TryGetValue<int>(out var number) ? number : 0;
    string Text(string key) => reply[key] is JsonValue value && value.TryGetValue<string>(out var text) ? text : "";
    bool Flag(string key) => reply[key] is JsonValue value && value.TryGetValue<bool>(out var flag) && flag;

    /// Remote terminal sessions open on this PC right now; the tray icon gets an orange ring while any is.
    public int OpenTerminals => (reply["terminals"] as JsonArray)?.Count ?? 0;

    public Uri? Controller => Uri.TryCreate(Text("controller"), UriKind.Absolute, out var uri) ? uri : null;

    /// Shows the flyout above the notification area, at the bottom right of the work area.
    public void ShowNearTray()
    {
        Show();
        Activate();
        Place();
        Refresh();
    }

    void Place()
    {
        var area = SystemParameters.WorkArea;
        MaxHeight = Math.Max(200, area.Height - 16);
        Left = area.Right - ActualWidth - 8;
        Top = area.Bottom - ActualHeight - 8;
    }

    void OnSizeChanged(object sender, SizeChangedEventArgs e) => Place();
    void OnDeactivated(object? sender, EventArgs e) => Hide();

    public void Refresh() { if (!refreshing) Send("status"); }

    public async void Send(string command, Dictionary<string, string>? fields = null)
    {
        if (command == "status") refreshing = true;
        try
        {
            var answer = await Task.Run(() => ControlClient.Request(command, fields));
            if (command is "rescan" or "queue" or "end_terminal")
            {
                // Why: these answer with an acknowledgement, not a status snapshot.
                ShowMessage(answer["message"]?.GetValue<string>() ?? (command == "end_terminal" ? "Remote terminal ended" : "Saved"));
                Refresh();
                return;
            }
            reply = answer;
            if (command != "status") ShowMessage("");
            State = Flag("paused") ? WorkerState.Paused
                : reply["connected"] is JsonValue c && c.TryGetValue<bool>(out var connected) && !connected ? WorkerState.Unreachable
                : Number("running") > 0 ? WorkerState.Working
                : WorkerState.Idle;
        }
        catch (ControlClient.Failure failure)
        {
            if (failure.NotRunning) { State = WorkerState.NotRunning; reply = new JsonObject(); }
            if (command != "status") ShowMessage(failure.Message);
        }
        catch (Exception error)
        {
            if (command != "status") ShowMessage(error.Message);
        }
        finally
        {
            if (command == "status") refreshing = false;
        }
        Render();
        Changed?.Invoke();
    }

    void ShowMessage(string text)
    {
        Message.Text = text;
        Message.Visibility = string.IsNullOrEmpty(text) ? Visibility.Collapsed : Visibility.Visible;
    }

    void Render()
    {
        var running = State != WorkerState.NotRunning;
        NodeName.Text = Text("name") is { Length: > 0 } name ? name : Text("node") is { Length: > 0 } node ? node : "Xenia Worker";
        Summary.Text = SummaryText;
        Details.Visibility = running ? Visibility.Visible : Visibility.Collapsed;
        TerminalBanner.Visibility = OpenTerminals > 0 ? Visibility.Visible : Visibility.Collapsed;
        TerminalText.Text = OpenTerminals == 1 ? "Remote terminal open" : $"{OpenTerminals} remote terminals open";
        StartAppWorker.Content = main.WorkerRunning ? "Stop worker" : "Start worker";
        // Why: with the service installed, a second worker started by the app would be the same machine twice.
        AppWorker.Visibility = running || serviceVersion is not null ? Visibility.Collapsed : Visibility.Visible;
        InstallService.Visibility = serviceVersion is null ? Visibility.Visible : Visibility.Collapsed;
        ServiceInstalled.Visibility = serviceVersion is null ? Visibility.Collapsed : Visibility.Visible;
        ServiceVersion.Text = serviceVersion is null ? "" : "Background worker " + serviceVersion;
        InstallService.IsEnabled = CheckUpdates.IsEnabled = !serviceBusy;
        PauseResume.Content = State == WorkerState.Paused ? "Resume" : "Pause";
        var projects = (reply["policy"]?["projects"] as JsonArray)?.Select(p => p?.GetValue<string>()).Where(p => !string.IsNullOrEmpty(p)).ToList() ?? new();
        Allowed.Text = "Allowed here: " + (projects.Count == 0 ? "Every project" : string.Join(", ", projects));
        ControllerHost.Text = Controller is { } controller ? "Controller: " + controller.Host : "";
        OpenController.Visibility = Controller is null ? Visibility.Collapsed : Visibility.Visible;
        RenderQueues(reply["queues"] as JsonArray);
        QuitNote.Text = main.WorkerRunning
            ? "Quitting stops the worker this app started, after its runs finish."
            : "Quitting closes this app only; a background worker keeps running.";
    }

    void RenderQueues(JsonArray? queues)
    {
        Queues.Children.Clear();
        QueuesTitle.Visibility = queues is { Count: > 0 } ? Visibility.Visible : Visibility.Collapsed;
        if (queues is null) return;
        var toggle = (Style)FindResource(typeof(ToggleButton));
        foreach (var node in queues)
        {
            if (node is not JsonObject queue) continue;
            var project = queue["project_id"]?.GetValue<string>() ?? "";
            var name = queue["name"]?.GetValue<string>() ?? "Project";
            var state = queue["state"]?.GetValue<string>() ?? "ready";
            var mode = queue["mode"]?.GetValue<string>() ?? "on";
            var pending = queue["pending"] is JsonValue p && p.TryGetValue<bool>(out var isPending) && isPending;
            var row = new DockPanel { Margin = new Thickness(0, 0, 0, 4), Opacity = pending ? 0.6 : 1 };
            if (state == "ready")
            {
                var choices = new StackPanel { Orientation = Orientation.Horizontal };
                foreach (var (label, value) in new[] { ("Off", "off"), ("On", "on"), ("Auto", "auto") })
                {
                    var choice = new RadioButton { Content = label, GroupName = "queue-" + project, IsChecked = mode == value, Style = toggle, Padding = new Thickness(8, 2, 8, 2), MinWidth = 44 };
                    choice.ToolTip = "Off: no shared work. On: takes work sent to the project. Auto: also picks up ready Monti tickets.";
                    choice.Checked += (_, _) => { if (value != mode) Send("queue", new() { ["project"] = project, ["mode"] = value }); };
                    choices.Children.Add(choice);
                }
                DockPanel.SetDock(choices, Dock.Right);
                row.Children.Add(choices);
            }
            else
            {
                var why = new TextBlock { Text = state == "blocked" ? "Blocked here" : "Not checked out", Foreground = System.Windows.Media.Brushes.Gray };
                DockPanel.SetDock(why, Dock.Right);
                row.Children.Add(why);
            }
            row.Children.Add(new TextBlock { Text = name, VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis });
            Queues.Children.Add(row);
        }
    }

    void OnPauseResume(object sender, RoutedEventArgs e) => Send(State == WorkerState.Paused ? "resume" : "pause");
    void OnRescan(object sender, RoutedEventArgs e) => Send("rescan");
    void OnEndTerminal(object sender, RoutedEventArgs e) => Send("end_terminal");
    void OnOpenController(object sender, RoutedEventArgs e) => OpenControllerInBrowser();

    public void OpenControllerInBrowser()
    {
        if (Controller is { } controller) Process.Start(new ProcessStartInfo(controller.AbsoluteUri) { UseShellExecute = true });
    }

    void OnStartAppWorker(object sender, RoutedEventArgs e)
    {
        if (main.WorkerRunning) main.RequestStop(); else main.StartFromTray();
        Refresh();
    }

    void OnSettings(object sender, RoutedEventArgs e) { Hide(); main.ShowSettings(); }
    void OnQuit(object sender, RoutedEventArgs e) { Hide(); main.Quit(); }
}
