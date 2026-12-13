using System;
using System.Management.Automation;
using System.Management.Automation.Runspaces;
using System.Threading;

// A windowed host keeps the transfer dialog attached to Muisland, without a
// console window. Windows supplies the PowerShell runtime and WinForms.
public static class MuislandTransferHost
{
    [STAThread]
    public static int Main(string[] args)
    {
        if (args.Length != 6) return 1;
        try
        {
            using (var runspace = RunspaceFactory.CreateRunspace())
            {
                runspace.ApartmentState = ApartmentState.STA;
                runspace.ThreadOptions = PSThreadOptions.UseCurrentThread;
                runspace.Open();
                using (var shell = PowerShell.Create())
                {
                    shell.Runspace = runspace;
                    shell.AddCommand("Set-ExecutionPolicy")
                        .AddParameter("Scope", "Process")
                        .AddParameter("ExecutionPolicy", "Bypass")
                        .AddParameter("Force");
                    shell.Invoke();
                    if (shell.HadErrors) throw shell.Streams.Error[0].Exception;
                    shell.Commands.Clear();
                    shell.AddCommand(args[0])
                        .AddParameter(args[1] == "export" ? "GuiExport" : "GuiImport")
                        .AddParameter("OwnerWindow", long.Parse(args[2]))
                        .AddParameter("OwnerPid", int.Parse(args[3]))
                        .AddParameter("Language", int.Parse(args[4]))
                        .AddParameter("StorePath", args[5])
                        .AddParameter("Hosted");
                    var result = shell.Invoke();
                    if (shell.HadErrors)
                    {
                        Console.Error.WriteLine(shell.Streams.Error[0].Exception.GetBaseException().Message);
                        return 1;
                    }
                    return result.Count > 0 && result[result.Count - 1].BaseObject is bool &&
                        (bool)result[result.Count - 1].BaseObject ? 0 : 2;
                }
            }
        }
        catch (Exception error)
        {
            Console.Error.WriteLine(error.GetBaseException().Message);
            return 1;
        }
    }
}
