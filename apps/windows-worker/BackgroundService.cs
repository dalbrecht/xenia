using System.Diagnostics;
using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace XeniaWorker;

/// Installs and updates the background worker service (the "Xenia Worker" Scheduled Task and
/// its hourly updater) from the tray, so the worker keeps running when the app quits. The app
/// hands over its own pairing: `xenia-engine worker adopt` writes the credential and local
/// permissions to `%USERPROFILE%\.xenia-worker`, then `xenia-engine service install` copies the
/// engine and creates the tasks. All checks and file writing live in the tested engine; this
/// type only runs it and reports what it said.
public static class BackgroundService
{
    public sealed class Failure(string message) : Exception(message);

    static string DataDirectory => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "XeniaWorker");
    static string Engine => Path.Combine(AppContext.BaseDirectory, "xenia-engine.exe");

    /// Runs the engine and returns its standard output; a non-zero exit throws with its last
    /// error line, or the rollback outcome `service update` prints before exiting 1.
    static string Run(IEnumerable<string> arguments, IReadOnlyDictionary<string, string>? environment = null, string? input = null)
    {
        if (!File.Exists(Engine)) throw new Failure("This app is missing its worker engine; install it again.");
        var info = new ProcessStartInfo(Engine) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true, RedirectStandardInput = true };
        foreach (var argument in arguments) info.ArgumentList.Add(argument);
        if (environment is not null) foreach (var (key, value) in environment) info.Environment[key] = value;
        using var process = Process.Start(info) ?? throw new Failure("Could not start the worker engine.");
        // Why: read both streams concurrently so a chatty engine can never fill a pipe and hang.
        var errors = process.StandardError.ReadToEndAsync();
        var output = process.StandardOutput.ReadToEndAsync();
        if (input is not null) process.StandardInput.WriteLine(input);
        process.StandardInput.Close();
        process.WaitForExit();
        if (process.ExitCode == 0) return output.Result;
        var outcome = Parse(output.Result);
        if (Text(outcome, "result") == "rolled_back")
            throw new Failure($"Version {Text(outcome, "to")} did not start, so the worker went back to {Text(outcome, "from")}.");
        var line = errors.Result.Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).LastOrDefault();
        throw new Failure(string.IsNullOrEmpty(line) ? $"The installer stopped (exit {process.ExitCode})." : line);
    }

    public static JsonObject Parse(string output)
    {
        try { return JsonNode.Parse(output) as JsonObject ?? new JsonObject(); }
        catch (JsonException) { return new JsonObject(); }
    }

    public static string Text(JsonObject json, string key) => json[key] is JsonValue value && value.TryGetValue<string>(out var text) ? text : "";

    /// The installed service release, or null when the service is not installed.
    public static string? InstalledVersion()
    {
        var version = Text(Parse(Run(["service", "status"])), "installed");
        return version.Length == 0 ? null : version;
    }

    /// Hands the app's pairing to the service and installs it. The app's own worker must be stopped.
    /// Returns the installed version.
    public static string Install()
    {
        var path = Path.Combine(DataDirectory, "config.json");
        if (!File.Exists(path)) throw new Failure("Pair this PC first (Settings > Request access).");
        using var config = JsonDocument.Parse(File.ReadAllText(path));
        var root = config.RootElement;
        string Setting(string key) => root.TryGetProperty(key, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString()!.Trim() : "";
        bool Allowed(string key, bool fallback) => root.TryGetProperty(key, out var v) && v.ValueKind is JsonValueKind.True or JsonValueKind.False ? v.GetBoolean() : fallback;
        var controller = Setting("ControllerUrl");
        var node = Setting("Node");
        var name = Setting("Name");
        var token = Credentials.Load();
        if (controller.Length == 0) throw new Failure("Set the controller's HTTPS address in Settings first; an SSH tunnel only works while the app runs.");
        if (node.Length == 0 || token.Length == 0) throw new Failure("Pair this PC first (Settings > Request access).");
        var capacity = root.TryGetProperty("Capacity", out var c) && c.TryGetInt32(out var n) ? Math.Max(1, n) : 1;
        // The app's local permissions become worker.json's policy, where `xenia worker allow` can change them.
        var permissions = new Dictionary<string, string>
        {
            ["XENIA_ALLOW_CODEX"] = Allowed("AllowCodex", true) ? "1" : "0",
            ["XENIA_ALLOW_CLAUDE"] = Allowed("AllowClaude", true) ? "1" : "0",
            ["XENIA_ALLOW_PROJECT_CHECKOUT"] = Allowed("AllowCheckout", false) ? "1" : "0",
            ["XENIA_ALLOW_SETUP_SCRIPTS"] = Allowed("AllowSetup", false) ? "1" : "0",
            ["XENIA_ALLOW_CONTAINERS"] = Allowed("AllowContainers", false) ? "1" : "0",
            ["XENIA_ALLOW_TERMINAL"] = Allowed("AllowTerminal", false) ? "1" : "0",
            ["XENIA_ALLOWED_PROJECTS"] = Setting("AllowedProjects"),
            ["XENIA_CAPACITY"] = capacity.ToString(),
        };
        // Carries the app's undelivered reports over to the service.
        Run(["worker", "adopt", "--controller", controller, "--node-id", node, "--name", name.Length == 0 ? node : name, "--database", Path.Combine(DataDirectory, "worker.db")], permissions, token);
        var projects = Setting("Root");
        var environment = projects.Length == 0 ? null : new Dictionary<string, string> { ["XENIA_PROJECTS_ROOT"] = projects };
        return Text(Parse(Run(["service", "install"], environment)), "to");
    }

    /// Installs a newer release now instead of waiting for the hourly check, and says what happened.
    public static string Update()
    {
        var outcome = Parse(Run(["service", "update"]));
        return Text(outcome, "result") switch
        {
            "updated" => $"Updated to {Text(outcome, "to")}.",
            "up_to_date" => "Already up to date.",
            "deferred" => $"The worker is busy; it updates to {Text(outcome, "to")} once its runs finish.",
            "skipped" => $"{Text(outcome, "version")} failed to start here before, so it is skipped.",
            _ => "Checked for updates.",
        };
    }
}
