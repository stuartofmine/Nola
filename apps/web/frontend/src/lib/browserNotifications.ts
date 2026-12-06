export const notificationPreferenceKey = 'nola.browserNotifications.enabled';

type Environment = {
    supported(): boolean;
    permission(): NotificationPermission;
    read(): string | null;
    write(value: string): void;
    request(): Promise<NotificationPermission>;
    show(title: string, body: string): void;
};

export function createBrowserNotifications(environment: Environment) {
    const snapshot = () => {
        const supported = environment.supported();
        let enabled = false;
        try { enabled = environment.read() === 'true'; } catch { /* Optional preference is unavailable. */ }
        return { supported, enabled, permission: supported ? environment.permission() : 'unsupported' as const };
    };
    return {
        snapshot,
        async setEnabled(enabled: boolean) {
            if (enabled) {
                if (!environment.supported()) throw new Error('Notifications unavailable');
                const permission = environment.permission() === 'default' ? await environment.request() : environment.permission();
                if (permission !== 'granted') return false;
            }
            environment.write(String(enabled));
            return enabled;
        },
        test(title: string, body: string) {
            const state = snapshot();
            if (!state.supported || state.permission !== 'granted') throw new Error('Notifications unavailable');
            environment.show(title, body);
        },
    };
}

export const browserNotifications = createBrowserNotifications({
    supported: () => typeof window !== 'undefined' && window.isSecureContext && 'Notification' in window,
    permission: () => Notification.permission,
    read: () => localStorage.getItem(notificationPreferenceKey),
    write: value => localStorage.setItem(notificationPreferenceKey, value),
    request: () => Notification.requestPermission(),
    show: (title, body) => {
        const notification = new Notification(title, { body });
        notification.onclick = event => {
            event.preventDefault();
            window.focus();
            notification.close();
        };
    },
});
