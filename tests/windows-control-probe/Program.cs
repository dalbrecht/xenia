// One command per run: `Probe COMMAND [key=value ...]`; prints the reply as JSON.
using XeniaWorker;

var command = args.Length > 0 ? args[0] : "status";
var fields = args.Skip(1).Select(a => a.Split('=', 2)).Where(p => p.Length == 2).ToDictionary(p => p[0], p => p[1]);
try
{
    Console.WriteLine(ControlClient.Request(command, fields).ToJsonString());
}
catch (ControlClient.Failure failure)
{
    Console.WriteLine(failure.NotRunning ? "NOT_RUNNING" : "FAILED " + failure.Message);
    return 2;
}
return 0;
