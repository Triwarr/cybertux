// mac_click.swift <x> <y> [control]: moves the pointer there and clicks, with real events.
import CoreGraphics
import Foundation

let a = CommandLine.arguments
let p = CGPoint(x: Double(a[1])!, y: Double(a[2])!)
func send(_ t: CGEventType) {
    let e = CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)!
    e.flags = a.count > 3 ? .maskControl : []
    e.post(tap: .cghidEventTap)
    usleep(120_000)
}
send(.mouseMoved)
send(.leftMouseDown)
send(.leftMouseUp)
