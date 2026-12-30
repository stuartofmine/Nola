import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    fallback: ['如果浏览器无法内嵌显示，请在新窗口打开或下载 PDF。', 'If your browser cannot display the embedded preview, open the PDF in a new window or download it.', 'Falls die eingebettete Vorschau nicht verfügbar ist, öffne das PDF in einem neuen Fenster oder lade es herunter.', 'Si el navegador no muestra la vista integrada, abre el PDF en otra ventana o descárgalo.', 'Si le navigateur ne peut pas afficher cet aperçu, ouvrez le PDF dans une nouvelle fenêtre ou téléchargez-le.', '埋め込み表示ができない場合は、新しいウィンドウで開くかPDFをダウンロードしてください。', 'Если встроенный просмотр недоступен, откройте PDF в новом окне или скачайте его.', '如果瀏覽器無法內嵌顯示預覽，請在新視窗開啟或下載 PDF。', '브라우저에서 내장 미리보기를 표시할 수 없는 경우 새 창에서 PDF를 열거나 다운로드하세요.'],
    download: ['下载 PDF', 'Download PDF', 'PDF herunterladen', 'Descargar PDF', 'Télécharger le PDF', 'PDFをダウンロード', 'Скачать PDF', '下載 PDF', 'PDF 다운로드'],
    downloadFile: ['下载', 'Download', 'Herunterladen', 'Descargar', 'Télécharger', 'ダウンロード', 'Скачать', '下載', '다운로드'],
    title: ['PDF 预览', 'PDF preview', 'PDF-Vorschau', 'Vista previa de PDF', 'Aperçu PDF', 'PDF プレビュー', 'Просмотр PDF', 'PDF 預覽', 'PDF 미리보기'],
    upload: ['选择 PDF', 'Choose PDF', 'PDF auswählen', 'Elegir PDF', 'Choisir un PDF', 'PDF を選択', 'Выбрать PDF', '選擇 PDF', 'PDF 선택'],
    refresh: ['刷新列表', 'Refresh list', 'Liste aktualisieren', 'Actualizar lista', 'Actualiser la liste', '一覧を更新', 'Обновить список', '重新整理清單', '목록 새로고침'],
    loading: ['正在加载 PDF 列表…', 'Loading PDFs…', 'PDFs werden geladen…', 'Cargando archivos PDF…', 'Chargement des PDF…', 'PDF を読み込み中…', 'Загрузка PDF…', '正在載入 PDF 清單…', 'PDF 목록을 불러오는 중…'],
    empty: ['此会话还没有 PDF。', 'No PDFs in this conversation.', 'Keine PDFs in dieser Unterhaltung.', 'No hay archivos PDF en esta conversación.', 'Aucun PDF dans cette conversation.', 'この会話には PDF がありません。', 'В этом диалоге пока нет PDF.', '此對話尚無 PDF。', '이 대화에 PDF가 없습니다.'],
    remove: ['移除', 'Remove', 'Entfernen', 'Eliminar', 'Supprimer', '削除', 'Удалить', '移除', '제거'],
    previewTitle: ['预览 {name}', 'Preview {name}', 'Vorschau für {name}', 'Vista previa de {name}', 'Aperçu de {name}', '{name} をプレビュー', 'Просмотр {name}', '預覽 {name}', '{name} 미리보기'],
    openSeparate: ['在新窗口打开', 'Open in a new window', 'In neuem Fenster öffnen', 'Abrir en una ventana nueva', 'Ouvrir dans une nouvelle fenêtre', '新しいウィンドウで開く', 'Открыть в новом окне', '在新視窗開啟', '새 창에서 열기'],
    loadFailed: ['无法加载 PDF，请重试。', 'Could not load PDFs. Try again.', 'PDFs konnten nicht geladen werden. Bitte erneut versuchen.', 'No se pudieron cargar los PDF. Inténtalo de nuevo.', 'Impossible de charger les PDF. Réessayez.', 'PDF を読み込めません。再試行してください。', 'Не удалось загрузить PDF. Повторите попытку.', '無法載入 PDF，請重試。', 'PDF를 불러올 수 없습니다. 다시 시도하세요.'],
    previewUnavailable: ['此附件暂时无法预览。', 'Preview unavailable for this attachment.', 'Für diesen Anhang ist keine Vorschau verfügbar.', 'La vista previa de este adjunto no está disponible.', 'Aperçu indisponible pour cette pièce jointe.', 'この添付ファイルはプレビューできません。', 'Предпросмотр этого вложения недоступен.', '此附件暫時無法預覽。', '이 첨부 파일은 미리 볼 수 없습니다.'],
    imagePreview: ['查看图片', 'View image', 'Bild ansehen', 'Ver imagen', 'Voir l’image', '画像を表示', 'Открыть изображение', '檢視圖片', '이미지 보기'],
    videoPreview: ['查看视频', 'View video', 'Video ansehen', 'Ver vídeo', 'Voir la vidéo', '動画を表示', 'Открыть видео', '檢視影片', '동영상 보기'],
};

export const chatResourceMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatResource.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
