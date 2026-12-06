import Foundation
import Tauri
import UIKit
import WebKit

private struct ShareFileArgs: Decodable {
    let path: String
}

final class SenditMobilePlugin: Plugin {
    private weak var webView: WKWebView?

    @objc override public func load(webview: WKWebView) {
        webView = webview
    }

    @objc public func shareFile(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(ShareFileArgs.self)
        let file = URL(fileURLWithPath: args.path)
        DispatchQueue.main.async { [weak self] in
            guard let window = self?.webView?.window,
                  var host = window.rootViewController else {
                invoke.reject("Sendit is not visible")
                return
            }
            while let presented = host.presentedViewController {
                host = presented
            }
            let activity = UIActivityViewController(activityItems: [file], applicationActivities: nil)
            if let popover = activity.popoverPresentationController {
                popover.sourceView = host.view
                popover.sourceRect = CGRect(x: host.view.bounds.midX, y: host.view.bounds.midY, width: 1, height: 1)
                popover.permittedArrowDirections = []
            }
            host.present(activity, animated: true) { invoke.resolve() }
        }
    }
}

@_cdecl("init_plugin_sendit_mobile")
func initPlugin() -> Plugin {
    SenditMobilePlugin()
}
