using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.Serialization;
using System.Runtime.InteropServices;
using System.Windows.Forms;
class ShutdownChecks {
 [DllImport("kernel32.dll")] static extern bool GetProcessShutdownParameters(out uint level,out uint flags);
 [STAThread] static int Main() {
  try {
   string root=AppDomain.CurrentDomain.BaseDirectory;
   string marker=Path.Combine(root,"stopped.txt");if(File.Exists(marker))File.Delete(marker);
   KassShutdown.Initialize();uint level,flags;if(!GetProcessShutdownParameters(out level,out flags)||level!=0x3ff)throw new Exception("Priorita shutdown non impostata");
   FormClosingEventArgs normal=new FormClosingEventArgs(CloseReason.UserClosing,false);
   if(KassShutdown.TrySystemClose(normal)||normal.Cancel||File.Exists(marker))throw new Exception("Chiusura normale modificata");
   Assembly app=Assembly.LoadFrom(Path.Combine(root,"Kass.exe"));Type type=app.GetType("KassWindow",true);
   object window=FormatterServices.GetUninitializedObject(type);
   FormClosingEventArgs shutdown=new FormClosingEventArgs(CloseReason.WindowsShutDown,true);
   Stopwatch watch=Stopwatch.StartNew();type.GetMethod("OnClosing",BindingFlags.NonPublic|BindingFlags.Instance|BindingFlags.DeclaredOnly).Invoke(window,new object[]{null,shutdown});
   if(shutdown.Cancel||!File.Exists(marker)||watch.ElapsedMilliseconds>4500)throw new Exception("Chiusura Windows non valida");
   if(KassShutdown.ShowCloseError("test","test",MessageBoxButtons.OK,MessageBoxIcon.Warning)!=DialogResult.OK)throw new Exception("Errore non soppresso durante shutdown");
   File.WriteAllText(Path.Combine(root,"scripts","stop.ps1"),"param([switch]$WindowsShutdown)\nStart-Sleep -Seconds 6\n");
   watch.Restart();KassShutdown.TrySystemClose(new FormClosingEventArgs(CloseReason.WindowsShutDown,false));
   if(watch.ElapsedMilliseconds<3300||watch.ElapsedMilliseconds>4500)throw new Exception("Timeout shutdown non rispettato");
   Console.WriteLine("OK: priorita Windows, chiusura normale invariata, arresto simulato, nessun dialogo e limite di attesa rispettato.");
   return 0;
  } catch(Exception ex){Console.Error.WriteLine(ex);return 1;}
 }
}

