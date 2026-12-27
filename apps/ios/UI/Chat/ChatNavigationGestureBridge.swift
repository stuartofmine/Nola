// SPDX-License-Identifier: AGPL-3.0-only
// Restore native interactive navigation when the chat uses its compact header.
import SwiftUI
import UIKit

struct ChatNavigationGestureBridge: UIViewControllerRepresentable {
    var isEnabled: Bool = true
    var hidesTabBarOnPush: Bool = false

    func makeUIViewController(context: Context) -> Controller {
        let controller = Controller()
        controller.gestureEnabled = isEnabled
        controller.hidesTabBarOnPush = hidesTabBarOnPush
        return controller
    }

    func updateUIViewController(_ controller: Controller, context: Context) {
        controller.hidesTabBarOnPush = hidesTabBarOnPush
        controller.gestureEnabled = isEnabled
    }

    final class Controller: UIViewController, UIGestureRecognizerDelegate {
        var hidesTabBarOnPush = false
        var gestureEnabled: Bool = true {
            didSet {
                attachIfNeeded()
                recognizer?.isEnabled = gestureEnabled
            }
        }
        private weak var recognizer: UIGestureRecognizer?
        private weak var originalDelegate: (any UIGestureRecognizerDelegate)?
        private var originallyEnabled = false

        override func loadView() {
            view = UIView()
            view.isUserInteractionEnabled = false
        }

        override func willMove(toParent parent: UIViewController?) {
            super.willMove(toParent: parent)
            if parent == nil {
                restoreGesture()
            }
        }

        override func didMove(toParent parent: UIViewController?) {
            super.didMove(toParent: parent)
            if parent != nil {
                attachIfNeeded()
            } else {
                restoreGesture()
            }
        }

        deinit {
            let rec = recognizer
            let orig = originalDelegate
            let wasEnabled = originallyEnabled
            if let rec, rec.delegate === self {
                rec.delegate = orig
                rec.isEnabled = wasEnabled
            }
        }

        override func viewWillAppear(_ animated: Bool) {
            super.viewWillAppear(animated)
            // SwiftUI can defer the tab bar preference until the push finishes.
            // Settle the incoming view's safe area before the first frame. The
            // navigation path still owns visibility, including interactive pops.
            guard #available(iOS 18, *), hidesTabBarOnPush, traitCollection.horizontalSizeClass == .compact,
                  let tabs = tabBarController, !tabs.isTabBarHidden else { return }
            tabs.setTabBarHidden(true, animated: false)
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            attachIfNeeded()
        }

        override func viewDidDisappear(_ animated: Bool) {
            super.viewDidDisappear(animated)
            restoreGesture()
        }

        private func attachIfNeeded() {
            guard let nav = navigationController, let gesture = nav.interactivePopGestureRecognizer else { return }
            if let coordinator = nav.transitionCoordinator {
                coordinator.animate(alongsideTransition: nil) { [weak self] _ in
                    self?.attachIfNeeded()
                }
                return
            }
            if gesture.delegate !== self {
                recognizer = gesture
                if gesture.delegate !== self {
                    originalDelegate = gesture.delegate
                }
                originallyEnabled = gesture.isEnabled
                gesture.delegate = self
            }
            gesture.isEnabled = gestureEnabled
        }

        private func restoreGesture() {
            guard let recognizer, recognizer.delegate === self else { return }
            recognizer.delegate = originalDelegate
            recognizer.isEnabled = originallyEnabled
            self.recognizer = nil
        }

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard gestureEnabled, let navigationController else { return false }
            return navigationController.viewControllers.count > 1
                && navigationController.transitionCoordinator == nil
                && navigationController.presentedViewController == nil
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldBeRequiredToFailBy otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            gestureEnabled && gestureRecognizer === recognizer
        }
    }
}
