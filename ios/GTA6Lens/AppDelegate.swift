// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 DVS-code
import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    var window: UIWindow?

    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        let window = UIWindow(frame: UIScreen.main.bounds)
        window.rootViewController = MainViewController()
        window.makeKeyAndVisible()
        self.window = window
        application.isIdleTimerDisabled = true       // filming: never auto-lock
        return true
    }

    /// gta6lens://pair?u=<https link from the PC's QR>  (optional deep link)
    func application(_ app: UIApplication, open url: URL,
                     options: [UIApplication.OpenURLOptionsKey: Any] = [:]) -> Bool {
        guard let main = window?.rootViewController as? MainViewController,
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let raw = items.first(where: { $0.name == "u" })?.value,
              let link = PairLink(raw) else { return false }
        main.open(link)
        return true
    }
}
