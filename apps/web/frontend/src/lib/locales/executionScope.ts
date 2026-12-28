import type { Locale } from '../i18n';
const languages: Locale[] = ['zh-Hans','en','de','es','fr','ja','ru','zh-Hant','ko'];
const entries: Record<string,readonly string[]> = {
    "local": [
        "工具执行位置：本机；使用此设备可用的工具与文件。",
        "Tools run locally, using this device’s available tools and files.",
        "Werkzeuge laufen lokal und verwenden die Werkzeuge und Dateien dieses Geräts.",
        "Las herramientas se ejecutan localmente con los recursos y archivos de este dispositivo.",
        "Les outils s’exécutent localement avec les ressources et fichiers de cet appareil.",
        "ツールはこの端末で実行され、この端末の利用可能なツールとファイルを使用します。",
        "Инструменты выполняются локально, используя доступные ресурсы и файлы этого устройства.",
        "工具執行位置：本機；使用此裝置可用的工具與檔案。",
        "도구가 로컬에서 실행되며 이 기기에서 사용 가능한 도구와 파일을 사용합니다."
    ],
    "host": [
        "工具在所选宿主机上运行，使用那里的文件。访问本机还需要单独授权。",
        "Tools run on the selected host and use its files. Access to this device requires separate permission.",
        "Tools laufen auf dem gewählten Host und nutzen dessen Dateien. Der Zugriff auf dieses Gerät erfordert eine eigene Freigabe.",
        "Las herramientas se ejecutan en el equipo elegido y usan sus archivos. El acceso a este dispositivo requiere otro permiso.",
        "Les outils s’exécutent sur l’hôte choisi et utilisent ses fichiers. L’accès à cet appareil nécessite une autorisation distincte.",
        "ツールは選択したホスト上で実行され、ホストのファイルを使います。この端末へのアクセスには別途許可が必要です。",
        "Инструменты работают на выбранном компьютере и используют его файлы. Доступ к этому устройству нужно разрешить отдельно.",
        "工具在所選的主機上執行，使用該主機的檔案。存取此裝置需要另外授權。",
        "도구는 선택한 호스트에서 실행되며 해당 호스트의 파일을 사용합니다. 이 기기에 접근하려면 별도 권한이 필요합니다."
    ],
    "child": [
        "子任务有独立的上下文，只能使用分配给它的权限。",
        "Each subtask has its own context and only the permissions it was given.",
        "Jede Teilaufgabe hat ihren eigenen Kontext und nur die ihr erteilten Berechtigungen.",
        "Cada subtarea tiene su propio contexto y solo los permisos que se le han asignado.",
        "Chaque sous-tâche a son propre contexte et uniquement les autorisations qui lui sont accordées.",
        "子タスクは個別のコンテキストを持ち、割り当てられた権限の範囲で動作します。",
        "У каждой подзадачи свой контекст и только те права, которые ей предоставили.",
        "子任務有獨立的上下文，只能使用分配給它的權限。",
        "하위 작업은 각각 독립된 컨텍스트를 사용하며 부여된 권한 안에서만 실행됩니다."
    ],
    "noApprovalBridge": [
        "以下代理无法通过 Nola 请求确认，需要审批的操作可能会被拒绝。",
        "These agents can’t request approval in Nola. Actions that require approval may be blocked.",
        "Diese Agenten können in Nola keine Freigabe anfordern. Aktionen, die eine Bestätigung erfordern, können blockiert werden.",
        "Estos agentes no pueden pedir autorización en Nola. Las acciones que la requieran podrían bloquearse.",
        "Ces agents ne peuvent pas demander de confirmation dans Nola. Les actions nécessitant un accord peuvent être bloquées.",
        "次のエージェントは Nola で承認を求められません。確認が必要な操作は拒否されることがあります。",
        "Эти агенты не могут запросить подтверждение в Nola. Действия, требующие одобрения, могут быть заблокированы.",
        "以下代理無法透過 Nola 要求確認，需要核准的操作可能會遭到拒絕。",
        "다음 에이전트는 Nola에서 승인을 요청할 수 없습니다. 승인이 필요한 작업은 차단될 수 있습니다."
    ]
};
export const executionScopeMessages = Object.fromEntries(languages.map((language,index)=>[language,Object.fromEntries(Object.entries(entries).map(([key,values])=>['execution.scope.'+key,values[index]]))]));
