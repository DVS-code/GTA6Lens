// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 DVS-code
import ARKit
import UIKit
import WebKit

/// The GTA6Lens phone page (served by the PC) in a web view, plus ARKit.
/// Every ARKit frame's camera pose -- position in metres and rotation, in
/// the screen's orientation -- goes to the page's HLTracking.nativePose(),
/// which sends it to the PC like any other phone sample. The page keeps all
/// the UI, the live view and the controls, so updating GTA6Lens on the PC
/// updates the app's screens too.
final class MainViewController: UIViewController, WKNavigationDelegate, WKUIDelegate,
                                WKScriptMessageHandler, ARSessionDelegate {
    private var webView: WKWebView!
    private let arSession = ARSession()
    private var arRunning = false
    private var jsBusy = false
    private var link: PairLink?
    private var pageReady = false
    private let errorView = ErrorView()
    private var retryTimer: Timer?
    private var certRejected = false

    override var prefersStatusBarHidden: Bool { true }
    override var prefersHomeIndicatorAutoHidden: Bool { true }
    override var preferredScreenEdgesDeferringSystemGestures: UIRectEdge { .bottom }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor(red: 0.055, green: 0.055, blue: 0.063, alpha: 1)
        makeWebView()

        errorView.isHidden = true
        errorView.frame = view.bounds
        errorView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        errorView.onRetry = { [weak self] in self?.reload() }
        errorView.onScan = { [weak self] in self?.showScanner() }
        view.addSubview(errorView)

        arSession.delegate = self
        arSession.delegateQueue = .main

        let nc = NotificationCenter.default
        nc.addObserver(self, selector: #selector(appActive),
                       name: UIApplication.didBecomeActiveNotification, object: nil)
        nc.addObserver(self, selector: #selector(appInactive),
                       name: UIApplication.willResignActiveNotification, object: nil)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if link == nil {
            if let saved = PairLink.load() { open(saved) } else { showScanner() }
        }
    }

    // MARK: web view

    private func makeWebView() {
        let config = WKWebViewConfiguration()
        config.allowsInlineMediaPlayback = true
        config.mediaTypesRequiringUserActionForPlayback = []
        config.userContentController.add(WeakScriptHandler(self), name: "gta6lens")
        let web = WKWebView(frame: view.bounds, configuration: config)
        web.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        web.isOpaque = false
        web.backgroundColor = UIColor(red: 0.055, green: 0.055, blue: 0.063, alpha: 1)
        web.scrollView.backgroundColor = UIColor(red: 0.055, green: 0.055, blue: 0.063, alpha: 1)
        web.scrollView.isScrollEnabled = false
        web.scrollView.bounces = false
        web.scrollView.contentInsetAdjustmentBehavior = .never
        web.navigationDelegate = self
        web.uiDelegate = self
        view.addSubview(web)
        webView = web
    }

    func open(_ newLink: PairLink) {
        if let presented = presentedViewController { presented.dismiss(animated: true) }
        link = newLink
        newLink.save()
        reload()
    }

    private func reload() {
        guard let link else { showScanner(); return }
        retryTimer?.invalidate()
        certRejected = false
        errorView.isHidden = true
        pageReady = false
        webView.load(URLRequest(url: link.url, cachePolicy: .reloadIgnoringLocalCacheData,
                                timeoutInterval: 10))
    }

    private func showScanner() {
        stopAR()
        guard presentedViewController == nil else { return }
        let scanner = ScannerViewController()
        scanner.modalPresentationStyle = .fullScreen
        scanner.onLink = { [weak self] link in self?.open(link) }
        present(scanner, animated: true)
    }

    /// While the PC can't be reached, try again every 3 s without touching the
    /// message, so the page appears by itself once GTA6Lens is started.
    private func scheduleRetry() {
        retryTimer?.invalidate()
        retryTimer = Timer.scheduledTimer(withTimeInterval: 3, repeats: false) { [weak self] _ in
            guard let self, !self.errorView.isHidden, !self.certRejected,
                  self.presentedViewController == nil, let link = self.link else { return }
            self.webView.load(URLRequest(url: link.url, cachePolicy: .reloadIgnoringLocalCacheData,
                                         timeoutInterval: 6))
        }
    }

    private func showError(_ message: String) {
        stopAR()
        errorView.message.text = message
        errorView.isHidden = false
    }

    /// The PC's HTTPS certificate is self-signed: trust it only if it is the
    /// exact certificate from the pairing QR code.
    func webView(_ webView: WKWebView, didReceive challenge: URLAuthenticationChallenge,
                 completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        let space = challenge.protectionSpace
        guard space.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = space.serverTrust, var current = link, space.host == current.host else {
            completionHandler(.performDefaultHandling, nil)
            return
        }
        if current.accepts(trust) {
            if current != link { link = current; current.save() }
            completionHandler(.useCredential, URLCredential(trust: trust))
        } else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            certRejected = true
            retryTimer?.invalidate()
            showError("This isn't the PC you paired with (its security certificate changed). Scan the QR code again.")
        }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        pageReady = true
        retryTimer?.invalidate()
        errorView.isHidden = true
        startAR()
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
                 withError error: Error) {
        if certRejected { return }
        if errorView.isHidden {
            showError("Can't reach GTA6Lens on your PC.\nOpen GTA6Lens on the PC and press Start. This phone keeps trying (same Wi-Fi as the PC).")
        }
        scheduleRetry()
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        showError("Lost the connection to your PC. Trying again…")
        scheduleRetry()
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { reload() }

    // window.confirm() from the page ("Forget this PC?")
    func webView(_ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping (Bool) -> Void) {
        let alert = UIAlertController(title: nil, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in completionHandler(false) })
        alert.addAction(UIAlertAction(title: "OK", style: .destructive) { _ in completionHandler(true) })
        present(alert, animated: true)
    }

    func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping () -> Void) {
        let alert = UIAlertController(title: nil, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler() })
        present(alert, animated: true)
    }

    /// Messages from the page: {"cmd": "scan"} (pair with a PC again).
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? [String: Any], let cmd = body["cmd"] as? String else { return }
        switch cmd {
        case "scan", "forget":
            PairLink.forget()
            link = nil
            showScanner()
        default:
            break
        }
    }

    // MARK: ARKit

    private func startAR() {
        guard pageReady, !arRunning, ARWorldTrackingConfiguration.isSupported else { return }
        let config = ARWorldTrackingConfiguration()
        config.worldAlignment = .gravity                 // Y up, so pitch and roll are level
        // Tracking doesn't need a sharp image: the smallest camera format
        // saves battery and heat next to the live video.
        if let small = ARWorldTrackingConfiguration.supportedVideoFormats.min(by: {
            $0.imageResolution.width * $0.imageResolution.height
                < $1.imageResolution.width * $1.imageResolution.height
        }) {
            config.videoFormat = small
        }
        arSession.run(config, options: [.resetTracking, .removeExistingAnchors])
        arRunning = true
    }

    private func stopAR() {
        guard arRunning else { return }
        arSession.pause()
        arRunning = false
        jsBusy = false
        webView?.evaluateJavaScript("window.HLTracking && HLTracking.nativeStopped()")
    }

    func session(_ session: ARSession, didUpdate frame: ARFrame) {
        guard arRunning, !jsBusy else { return }        // never queue up behind the page
        let orientation = view.window?.windowScene?.interfaceOrientation ?? .portrait
        // camera-to-world in the screen's orientation: X right, Y up, -Z forward
        let m = frame.camera.viewMatrix(for: orientation).inverse
        let rotation = simd_quatf(simd_float3x3(
            SIMD3(m.columns.0.x, m.columns.0.y, m.columns.0.z),
            SIMD3(m.columns.1.x, m.columns.1.y, m.columns.1.z),
            SIMD3(m.columns.2.x, m.columns.2.y, m.columns.2.z)))
        var ok = false
        if case .normal = frame.camera.trackingState { ok = true }
        let p = m.columns.3
        let js = String(format: "window.HLTracking&&HLTracking.nativePose(%.6f,%.6f,%.6f,%.6f,%.4f,%.4f,%.4f,%d)",
                        rotation.imag.x, rotation.imag.y, rotation.imag.z, rotation.real,
                        p.x, p.y, p.z, ok ? 1 : 0)
        jsBusy = true
        webView.evaluateJavaScript(js) { [weak self] _, _ in self?.jsBusy = false }
    }

    func sessionWasInterrupted(_ session: ARSession) {
        // ARKit may restart its world after this: the page starts afresh
        // (like a recenter) when poses come back.
        webView.evaluateJavaScript("window.HLTracking && HLTracking.nativeStopped()")
    }

    func session(_ session: ARSession, didFailWithError error: Error) {
        arRunning = false
        webView.evaluateJavaScript("window.HLTracking && HLTracking.nativeStopped()")
    }

    @objc private func appActive() { if pageReady { startAR() } }
    @objc private func appInactive() { stopAR() }
}

/// Avoids the web view keeping its message handler (this controller) alive.
private final class WeakScriptHandler: NSObject, WKScriptMessageHandler {
    weak var target: WKScriptMessageHandler?
    init(_ target: WKScriptMessageHandler) { self.target = target }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.userContentController(controller, didReceive: message)
    }
}

/// "Can't reach your PC" screen with Retry and Scan again.
private final class ErrorView: UIView {
    let message = UILabel()
    var onRetry: (() -> Void)?
    var onScan: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = UIColor(red: 0.055, green: 0.055, blue: 0.063, alpha: 1)
        message.textColor = UIColor(white: 0.95, alpha: 1)
        message.font = .systemFont(ofSize: 17, weight: .medium)
        message.numberOfLines = 0
        message.textAlignment = .center

        let accent = UIColor(red: 1.0, green: 0.239, blue: 0.498, alpha: 1)
        let retry = UIButton(type: .system)
        retry.setTitle("Try again", for: .normal)
        retry.titleLabel?.font = .systemFont(ofSize: 17, weight: .semibold)
        retry.backgroundColor = accent
        retry.setTitleColor(.white, for: .normal)
        retry.layer.cornerRadius = 12
        retry.addTarget(self, action: #selector(retryTapped), for: .touchUpInside)

        let scan = UIButton(type: .system)
        scan.setTitle("Scan the QR code again", for: .normal)
        scan.tintColor = accent
        scan.addTarget(self, action: #selector(scanTapped), for: .touchUpInside)

        let stack = UIStackView(arrangedSubviews: [message, retry, scan])
        stack.axis = .vertical
        stack.spacing = 18
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 32),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -32),
            retry.heightAnchor.constraint(equalToConstant: 44),
        ])
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    @objc private func retryTapped() { onRetry?() }
    @objc private func scanTapped() { onScan?() }
}
