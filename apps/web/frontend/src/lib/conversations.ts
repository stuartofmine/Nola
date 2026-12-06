export function conversationHref(id: string): string {
    return `/chat?conversation=${encodeURIComponent(id)}`;
}
