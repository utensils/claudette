// winit forwards only the combined Option, Shift, Command and Control flags
// to egui. Keep the side of the key for physical hold bindings. This monitor
// receives modifier changes in the active application only, never typed text.
import AppKit

private var flagsMonitor: Any?
private var pendingChanges: [UInt32] = []

// Called from the UI thread. Zero ends the batch. The high byte contains
// the virtual key and the low 24 bits include the device-dependent flags.
@_cdecl("claudette_egui_take_modifier")
public func claudette_egui_take_modifier() -> UInt32 {
    guard Thread.isMainThread else { return 0 }
    if flagsMonitor == nil {
        flagsMonitor = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged) { event in
            if NSApp.isActive, let window = NSApp.keyWindow, event.window == nil || event.window == window {
                let change = UInt32(event.keyCode) << 24
                    | UInt32(event.modifierFlags.rawValue & 0x00ff_ffff)
                if pendingChanges.count == 32 { pendingChanges.removeFirst() }
                pendingChanges.append(change)
            }
            return event
        }
    }
    if !NSApp.isActive || NSApp.keyWindow == nil {
        pendingChanges.removeAll(keepingCapacity: true)
    }
    return pendingChanges.isEmpty ? 0 : pendingChanges.removeFirst()
}
