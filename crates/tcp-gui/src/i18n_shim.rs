//! Languages.pas `TransStr`/`Load`: GUI strings by Delphi string ID through
//! `tcp_core::i18n`, with the caller's default for IDs the catalogs don't have
//! (`gui.*` port-only strings get Russian texts here).

/// Translate `id`; fall back to `default` when the current language lacks it.
pub fn tr(id: &str, default: &str) -> String {
    if let Some(rest) = id.strip_prefix("gui.") {
        if tcp_core::i18n::current().code == "ru"
            && let Some(text) = gui_ru(rest) {
                return text.to_owned();
            }
        return default.to_owned();
    }
    let text = tcp_core::i18n::tr(id);
    if text == id || text.is_empty() { default.to_owned() } else { text }
}

fn gui_ru(id: &str) -> Option<&'static str> {
    Some(match id {
        "dark" => "Тёмная тема",
        "hide" => "Свернуть в трей",
        "show.hide" => "Показать / скрыть",
        "zoom" => "Масштаб",
        "ms" => "мс",
        "tray.unavailable" => "Трей недоступен — сворачивание и закрытие работают как обычно.",
        "runtime.stub" => "Среда выполнения не подключена. Запустите с --demo для просмотра интерфейса.",
        "demo.banner" => "ДЕМО · Только синтетические данные. Tor не запущен, сеть не используется.",
        "reset.hint" => "Щелчок правой или средней кнопкой сбрасывает значение по умолчанию.",
        "err.no_tor" => "Не найден исполняемый файл tor (папка Tor рядом с программой или tor в PATH)",
        "err.start" => "Не удалось запустить tor",
        "err.control" => "Не удалось подключиться к управляющему порту",
        "err.control_lost" => "Соединение с управляющим портом потеряно",
        "err.exited" => "tor завершился",
        "err.dirs" => "Не удалось создать каталоги профиля",
        "col.id" => "ID",
        "col.flags" => "Флаги",
        "host" => "Адрес",
        "bridges.list" => "Встроенные мосты",
        "exit_policy" => "Политика выхода",
        "entry" => "Входные",
        "middle" => "Промежуточные",
        "exit" => "Выходные",
        "fallback_dirs" => "Резервные каталоги",
        "unique_by_type" => "Уникальность по типу узла",
        "read_only" => "Только чтение",
        "options.changed" => "Настройки изменены",
        "fav.entry" => "Избранные входные узлы",
        "fav.middle" => "Избранные промежуточные узлы",
        "fav.exit" => "Избранные выходные узлы",
        "fav.exclude" => "Исключённые узлы",
        "hs.name" => "Название",
        "hs.intro" => "Точек входа",
        "hs.streams" => "Макс. соединений",
        "hs.add_port" => "+ порт",
        "hs.add" => "+ Скрытый сервис",
        "options.applied" => "Настройки применены",
        "alive" => "Живые",
        "reverse" => "Инвертировать",
        "all_countries" => "Все страны",
        "all_lists" => "Любой список",
        "min_weight" => "Вес ≥ МиБ",
        "search" => "Поиск…",
        "add" => "Добавить",
        "remove" => "Удалить",
        "copy_fingerprint" => "Копировать отпечаток",
        "exits" => "Выходы",
        "user" => "Логин",
        "scan" => "Сканировать",
        "scan.new" => "Новые узлы",
        "scan.failed" => "Новые и недоступные",
        "scan.all" => "Все узлы",
        "scan.ping_all" => "Пинг всех узлов",
        "scan.alive_all" => "Доступность всех узлов",
        "scan.guards" => "Сторожевые узлы",
        "scan.selected" => "Выбранные узлы",
        "scan.stop" => "Остановить сканирование",
        "scan.busy" => "Сканирование уже идёт или отключено в настройках",
        "scan.error" => "Сканер",
        "scan.ping" => "Измерение пинга",
        "scan.alive" => "Проверка доступности",
        "autosel" => "Автоподбор узлов",
        "autosel.no_relays" => "Список узлов пуст",
        "autosel.done" => "Подобрано входных / промежуточных / выходных",
        "err.not_running" => "Сначала запустите Tor",
        "exit_proxy.add" => "+ Прокси",
        "exit_proxy.check" => "Проверить через Tor",
        "exit_proxy.ok" => "Работает",
        "exit_proxy.checking" => "Проверка…",
        "exit_proxy.fail" => "Ошибка",
        "exit_chain.started" => "Цепочка выхода запущена",
        "issue.transport_handler_missing" => "Не найдена программа подключаемого транспорта",
        "issue.similar_ports" => "Один и тот же порт используется несколько раз",
        "issue.invalid_port" => "Неверный порт",
        "issue.proxy_address_required" => "Не указан адрес прокси",
        "issue.invalid_bridge" => "Неверный мост",
        "issue.no_bridges" => "В списке нет подходящих мостов",
        "issue.invalid_hs_name" => "Неверное или повторяющееся имя скрытого сервиса",
        "issue.hs_no_ports" => "У скрытого сервиса не указаны порты",
        _ => return None,
    })
}
