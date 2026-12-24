"""Runs the lldb commands in $RUSTNET_LLDB_COMMANDS (a JSON array) the way CodeLLDB
does: asynchronously, with another thread handling the process's events. That
thread starts late, as it does on a busy machine. Prints the states the process
went through, or the command that failed.

Load it into lldb with `command script import`.
"""

import json
import os
import threading
import time

import lldb


def main():
    debugger = lldb.SBDebugger.Create()
    debugger.SetAsync(True)
    listener = debugger.GetListener()
    states = []
    done = threading.Event()

    def handle_events():
        time.sleep(0.5)
        while not done.is_set():
            event = lldb.SBEvent()
            if listener.WaitForEvent(1, event) and lldb.SBProcess.EventIsProcessEvent(event):
                state = lldb.SBProcess.GetStateFromEvent(event)
                states.append(lldb.SBDebugger.StateAsCString(state))
                if state == lldb.eStateExited:
                    done.set()

    thread = threading.Thread(target=handle_events)
    thread.start()
    interpreter = debugger.GetCommandInterpreter()
    for command in json.loads(os.environ["RUSTNET_LLDB_COMMANDS"]):
        result = lldb.SBCommandReturnObject()
        interpreter.HandleCommand(command, result)
        if not result.Succeeded():
            print(f"failed: {command}: {result.GetError()}")
            done.set()
            break
    done.wait(30)
    done.set()
    thread.join()
    print("states:", *states)
    lldb.SBDebugger.Destroy(debugger)


main()
