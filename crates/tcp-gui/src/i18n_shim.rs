//! Languages.pas `TransStr`/`Load`: GUI strings by Delphi string ID through
//! `tcp_core::i18n`, with the caller's default for IDs the catalogs don't have
//! (`gui.*` port-only strings get Russian texts here).

/// Language code (`ru`, `en`, …) for a Windows locale id stored in `Main/Language`.
pub fn language_for_locale(locale: i64) -> String {
    tcp_core::i18n::available_languages(None)
        .ok()
        .and_then(|langs| {
            langs.into_iter().find(|(_, info)| i64::from(info.locale) == locale).map(|(code, _)| code)
        })
        .unwrap_or_else(|| "ru".to_owned())
}

/// `GetLangList` default: the OS language when a translation exists, Russian for
/// Ukrainian/Belarusian systems, otherwise English.
pub fn system_language_locale() -> i64 {
    let tag = sys_locale::get_locale().unwrap_or_default();
    system_language_for_tag(&tag)
}

fn system_language_for_tag(tag: &str) -> i64 {
    let langs = tcp_core::i18n::available_languages(None).unwrap_or_default();
    let find = |code: &str| langs.iter().find(|(c, _)| c == code).map(|(_, info)| i64::from(info.locale));
    let primary = tag.split(['-', '_', '.']).next().unwrap_or_default().to_ascii_lowercase();
    let code = match primary.as_str() {
        "uk" | "be" => "ru",
        other => other,
    };
    find(code).or_else(|| find("en")).unwrap_or(1049)
}

/// Switches the global language if `locale` differs from the current one.
pub fn apply_language(locale: i64) {
    let code = language_for_locale(locale);
    if tcp_core::i18n::current().code != code
        && let Ok(lang) = tcp_core::i18n::Lang::select(&code, None) {
            tcp_core::i18n::set_language(lang);
        }
}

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
        "min_weight" => "Вес ≥ МБ",
        "search" => "Поиск…",
        "add" => "Добавить",
        "remove" => "Удалить",
        "copy_fingerprint" => "Копировать отпечаток",
        "exits" => "Выходы",
        "user" => "Логин",
        "language" => "Язык интерфейса",
        "tpl" => "Шаблоны",
        "tpl.countries" => "Страны",
        "tpl.routers" => "Избранные узлы",
        "tpl.excludes" => "Исключённые узлы",
        "tpl.save" => "Сохранить шаблон",
        "tpl.load" => "Загрузить",
        "extract" => "Извлечь данные",
        "extract.copied" => "Скопировано в буфер обмена",
        "ex.ipv4_port" => "IPv4:порт",
        "ex.ipv4" => "IPv4-адреса",
        "ex.ipv6" => "IPv6-адреса",
        "ex.ipv6_port" => "[IPv6]:порт",
        "ex.ipv4_socket" => "IPv4-сокеты",
        "ex.ipv6_socket" => "IPv6-сокеты",
        "ex.ipv4_cidr" => "IPv4 CIDR",
        "ex.hash" => "Хэши",
        "ex.nickname" => "Ники",
        "ex.country" => "Коды стран",
        "ex.ipv4_country" => "IPv4 + код страны",
        "ex.ipv6_country" => "IPv6 + код страны",
        "ex.ipv4_bridge" => "Мосты (IPv4)",
        "ex.ipv6_bridge" => "Мосты (IPv6)",
        "ex.fallback" => "Резервные каталоги (FallbackDir)",
        "ex.csv" => "CSV",
        "server.address" => "Адрес сервера",
        "server.fingerprint" => "Отпечаток",
        "server.bridge" => "Мост",
        "upnp.none" => "нет локального интерфейса или шлюза",
        "upnp.mapped" => "портов проброшено",
        "col.purpose" => "Назначение",
        "close_exit_circuits" => "Закрыть все выходные цепочки",
        "close_streams" => "Закрыть соединения",
        "circ.filter" => "Фильтр цепочек",
        "circ.hide_empty" => "Скрывать цепочки без соединений",
        "circ.always_exit" => "Всегда показывать выходную цепочку",
        "bridge.dead" => "Мост исключён после неудачных загрузок каталога",
        "transports" => "Подключаемые транспорты",
        "transports.names" => "Транспорты",
        "transports.handler" => "Обработчик",
        "transports.params" => "Параметры",
        "pt.client" => "Клиент",
        "pt.server" => "Сервер",
        "pt.both" => "Клиент и сервер",
        "pt.auto" => "Авто",
        "pt.enabled" => "Включён",
        "pt.disabled" => "Выключен",
        "pt.add" => "+ Транспорт",
        "pt.reset" => "Сбросить по умолчанию",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_language_follows_get_lang_list() {
        assert_eq!(system_language_for_tag("ru-RU"), 1049);
        assert_eq!(system_language_for_tag("uk-UA"), 1049);
        assert_eq!(system_language_for_tag("de-AT"), 1031);
        assert_eq!(system_language_for_tag("fr-FR"), 1033);
        assert_eq!(system_language_for_tag(""), 1033);
        assert_eq!(language_for_locale(1031), "de");
    }
}
