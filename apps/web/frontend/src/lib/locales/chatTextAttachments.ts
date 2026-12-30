import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    busy: ['正在发送或读取附件，请稍后再添加文件。', 'A submission or file read is in progress. Add files after it finishes.', 'Eine Übermittlung oder ein Dateilesevorgang läuft. Fügen Sie Dateien danach hinzu.', 'Hay un envío o lectura de archivos en curso. Añade archivos cuando termine.', 'Un envoi ou une lecture est en cours. Ajoutez les fichiers après sa fin.', '送信またはファイル読み込み中です。完了後にファイルを追加してください。', 'Выполняется отправка или чтение файла. Добавьте файлы после завершения.', '正在傳送訊息或讀取附件，請等完成後再新增檔案。', '전송 또는 파일 읽기가 진행 중입니다. 완료된 후 파일을 추가하세요.'],
    title: ['文本附件', 'Text attachments', 'Textanhänge', 'Adjuntos de texto', 'Pièces jointes texte', 'テキスト添付', 'Текстовые вложения', '文字附件', '텍스트 첨부 파일'],
    select: ['添加文本文件', 'Add text files', 'Textdateien hinzufügen', 'Añadir archivos de texto', 'Ajouter des fichiers texte', 'テキストファイルを追加', 'Добавить текстовые файлы', '新增文字檔案', '텍스트 파일 추가'],
    help: ['可添加文本、PDF 和 Office 文档，每个文件最多 20 MiB。', 'Add text, PDF and Office files up to 20 MiB each.', 'Text-, PDF- und Office-Dateien bis jeweils 20 MiB hinzufügen.', 'Añade archivos de texto, PDF y Office de hasta 20 MiB cada uno.', 'Ajoutez des fichiers texte, PDF et Office de 20 Mio maximum chacun.', 'テキスト、PDF、Office ファイルを追加できます（各 20 MiB まで）。', 'Можно добавлять текстовые файлы, PDF и документы Office до 20 МиБ каждый.', '可加入文字、PDF 和 Office 文件，每個檔案最多 20 MiB。', '텍스트, PDF, Office 파일을 각각 최대 20 MiB까지 추가할 수 있습니다.'],
    reading: ['正在读取文件…', 'Reading files…', 'Dateien werden gelesen…', 'Leyendo archivos…', 'Lecture des fichiers…', 'ファイルを読み込み中…', 'Чтение файлов…', '正在讀取檔案…', '파일 읽는 중…'],
    remove: ['移除 {name}', 'Remove {name}', '{name} entfernen', 'Quitar {name}', 'Retirer {name}', '{name} を削除', 'Удалить {name}', '移除 {name}', '{name} 제거'],
    partialFile: ['仅添加了文件的部分内容。', 'Only part of the file was added.', 'Nur ein Teil der Datei wurde hinzugefügt.', 'Solo se añadió parte del archivo.', 'Seule une partie du fichier a été ajoutée.', 'ファイルの一部のみ追加しました。', 'Добавлена только часть файла.', '僅加入了檔案的部分內容。', '파일의 일부만 추가했습니다.'],
    invalidFile: ['部分文件未添加。请检查文件是否可读，且每个文件不超过 20 MiB。', 'Some files could not be added. Check that each is readable and no larger than 20 MiB.', 'Einige Dateien konnten nicht hinzugefügt werden. Prüfe, ob jede Datei lesbar und höchstens 20 MiB groß ist.', 'No se pudieron añadir algunos archivos. Comprueba que se puedan leer y no superen los 20 MiB cada uno.', 'Certains fichiers n’ont pas été ajoutés. Vérifiez que chacun est lisible et ne dépasse pas 20 Mio.', '一部のファイルを追加できませんでした。各ファイルが読み取り可能で、20 MiB 以下か確認してください。', 'Некоторые файлы не добавлены. Убедитесь, что каждый файл читается и не превышает 20 МиБ.', '部分檔案未加入。請確認每個檔案都可讀取且不超過 20 MiB。', '일부 파일을 추가할 수 없습니다. 각 파일을 읽을 수 있고 크기가 20 MiB 이하인지 확인하세요.'],
    preview: ['预览 {name}', 'Preview {name}', '{name} anzeigen', 'Vista previa de {name}', 'Aperçu de {name}', '{name} をプレビュー', 'Просмотр {name}', '預覽 {name}', '{name} 미리보기'],
};

export const chatTextAttachmentMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatTextAttachment.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
