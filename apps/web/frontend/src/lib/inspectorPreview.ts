export type InspectorPreviewItem = {
    title: string;
    subtitle?: string;
    kind: 'image' | 'video' | 'pdf' | 'text' | 'file';
    mimeType?: string;
    path?: string;
    imageUrl?: string;
    videoUrl?: string;
    pdfUrl?: string;
    text?: string;
};
