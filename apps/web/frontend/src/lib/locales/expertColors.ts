import type { Locale } from '../i18n';
const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly string[]> = {
    configure: ['配置 {name} · 气泡颜色', 'Configure {name} · Bubble color', '{name} konfigurieren · Blasenfarbe', 'Configurar {name} · Color de burbuja', 'Configurer {name} · Couleur de bulle', '{name}の設定 · 吹き出しの色', 'Настроить {name} · Цвет сообщения', '設定 {name} · 氣泡顏色', '{name} 설정 · 말풍선 색상'],
    bubble: ['气泡颜色', 'Bubble color', 'Blasenfarbe', 'Color de burbuja', 'Couleur de bulle', '吹き出しの色', 'Цвет сообщения', '氣泡顏色', '말풍선 색상'],
    preview: ['这是尚未保存的颜色预览。', 'This color preview is not saved yet.', 'Diese Farbvorschau ist noch nicht gespeichert.', 'Esta vista previa aún no está guardada.', 'Cet aperçu de couleur n’est pas encore enregistré.', 'この色のプレビューはまだ保存されていません。', 'Этот цвет ещё не сохранён.', '此顏色預覽尚未儲存。', '이 색상 미리보기는 아직 저장되지 않았습니다.'],
    save: ['保存', 'Save', 'Speichern', 'Guardar', 'Enregistrer', '保存', 'Сохранить', '儲存', '저장'],
    sessionOnly: ['浏览器未能保存偏好；颜色仅在本页有效。', 'The browser could not save this preference; the color applies only on this page.', 'Der Browser konnte die Einstellung nicht speichern; die Farbe gilt nur auf dieser Seite.', 'El navegador no pudo guardar la preferencia; el color solo se aplica en esta página.', 'Le navigateur n’a pas pu enregistrer la préférence ; la couleur s’applique uniquement sur cette page.', '設定を保存できませんでした。色はこのページでのみ有効です。', 'Браузер не сохранил настройку; цвет действует только на этой странице.', '瀏覽器無法儲存此偏好設定；顏色僅於本頁生效。', '브라우저에 이 설정을 저장할 수 없어 색상이 이 페이지에만 적용됩니다.'],
    red: ['红', 'Red', 'Rot', 'Rojo', 'Rouge', '赤', 'Красный', '紅', '빨강'],
    orange: ['橙', 'Orange', 'Orange', 'Naranja', 'Orange', 'オレンジ', 'Оранжевый', '橙', '주황'],
    yellow: ['黄', 'Yellow', 'Gelb', 'Amarillo', 'Jaune', '黄', 'Жёлтый', '黃', '노랑'],
    green: ['绿', 'Green', 'Grün', 'Verde', 'Vert', '緑', 'Зелёный', '綠', '초록'],
    teal: ['青', 'Teal', 'Türkis', 'Verde azulado', 'Sarcelle', '青緑', 'Бирюзовый', '青', '청록'],
    blue: ['蓝', 'Blue', 'Blau', 'Azul', 'Bleu', '青', 'Синий', '藍', '파랑'],
    purple: ['紫', 'Purple', 'Violett', 'Morado', 'Violet', '紫', 'Фиолетовый', '紫', '보라'],
    pink: ['粉', 'Pink', 'Rosa', 'Rosa', 'Rose', 'ピンク', 'Розовый', '粉', '분홍'],
};
export const expertColorMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`expertColor.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
