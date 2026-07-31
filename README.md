# Archagent

Небольшой Rust-демон для macOS: читает физический угол крышки MacBook и запускает
настроенную команду при попадании угла в диапазон. Shell не используется — программа
и аргументы передаются напрямую в `Command`, поэтому кавычки и спецсимволы не
интерпретируются оболочкой.

## Совместимость

Нужен MacBook с доступным Lid Angle Sensor. Текущая реализация ищет Apple SPU sensor
`05ac:8104` с Device Orientation (`usage page 0x20`, `usage 0x8A`) и читает feature
report 1. На текущем Mac датчик можно увидеть как `las` командой `hidutil list`.
Права root не нужны. Модели, публикующие датчик с другим Product ID, пока не поддержаны.

Используемые `IOHIDManager` и `IOHIDDeviceGetReport` входят в публичный IOKit, но формат
Apple feature report (`[id, low_byte, high_byte]`) официально не документирован. Поэтому
после крупных обновлений macOS совместимость стоит перепроверять командой `archagent angle`.

На части старых MacBook датчика нет или macOS его не публикует. В этом случае программа
завершится с понятной ошибкой, не запуская действий.

## Сборка и проверка

```bash
cargo build --release
cargo run -- angle
cargo run -- monitor
cargo run -- creak --sound groan --preview
cargo run -- creak --sound drawer --preview
cargo run -- dim --dry-run
cargo run -- dim
cargo run -- brightness screen set 50
cargo run -- brightness keyboard up
```

Создайте рабочую конфигурацию из безопасного примера с уведомлением:

```bash
cp archagent.example.toml archagent.toml
cargo run -- check
cargo run -- run --dry-run
cargo run -- run
```

При запуске внутри уже активного диапазона действие подавляется. Сначала нужно выйти
из диапазона с учётом `hysteresis_deg`, а затем войти снова. Это защищает от случайного
запуска команды при старте демона или после временной ошибки датчика.

## Правила

Каждый блок `[[rule]]` поддерживает:

- `min_angle` и/или `max_angle` — диапазон срабатывания, от 0 до 360 градусов;
- `hold_ms` — сколько времени угол должен непрерывно оставаться в диапазоне;
- `hysteresis_deg` — насколько нужно выйти за границу, прежде чем правило снова взведётся;
- `program` и `args` — исполняемый файл и массив аргументов без shell;
- `enabled = false` — временно отключить правило.

Для запуска Shortcut используйте:

```toml
[[rule]]
name = "near-closed"
max_angle = 30
program = "/usr/bin/shortcuts"
args = ["run", "Имя моего Shortcut"]
```

Для фонового запуска через `launchd` лучше указывать абсолютные пути к программе,
конфигурации и всем запускаемым командам.

## Звуки движения крышки

Режим `creak` предлагает два синтезируемых звука на выбор:

- `groan` — низкое кряхтение во время движения крышки;
- `drawer` — скольжение, а при закрытии ниже 16° — одиночный удар ящика.

Частота, плотность щелчков и громкость зависят от угла, направления и скорости.
Внешние аудиофайлы не используются.

```bash
# Короткая проверка обоих вариантов без движения крышки
cargo run -- creak --sound groan --preview
cargo run -- creak --sound drawer --preview

# Звук во время реального движения крышки
cargo run -- creak --sound groan
cargo run -- creak --sound drawer

# Тише или громче: значение от 0 до 1
cargo run -- creak --sound drawer --volume 0.25
```

В Zed откройте Debug (`Cmd+Shift+D`) и выберите `Archagent: кряхтение` или
`Archagent: захлопывание ящика`, затем нажмите кнопку запуска. Оба профиля сначала
собирают проект, а затем отслеживают настоящую крышку до остановки через `Shift+F5`.

## Яркость при закрытии

Команда `dim` плавно уменьшает яркость встроенного экрана от исходного значения при
закрытии крышки от 90° до 15°. Ниже 15° остаётся 8% яркости. При обратном открытии,
ошибке датчика или остановке через `Ctrl+C` исходная яркость восстанавливается.

```bash
# Сначала показать расчёт, не меняя экран
cargo run -- dim --dry-run

# Включить реальное управление яркостью
cargo run -- dim

# Свои границы и минимальная яркость
cargo run -- dim --start-angle 80 --dark-angle 20 --min-brightness 0.12
```

В Zed выберите `Archagent: яркость при закрытии` и нажмите кнопку запуска.
На современных Mac используется системная служба DisplayServices, потому что старый
публичный IOKit-интерфейс не поддерживает встроенную подсветку Apple Silicon. Служба
загружается динамически и может измениться в будущих версиях macOS; сторонние утилиты
и разрешение Accessibility не нужны.

## Команды CLI

```text
archagent angle
archagent monitor [--interval-ms N]
archagent creak [--sound groan|drawer] [--volume 0..1] [--interval-ms N]
archagent creak [--sound groan|drawer] --preview
archagent dim [--start-angle DEG] [--dark-angle DEG] [--min-brightness 0..1]
              [--fade-ms N] [--hysteresis-deg DEG] [--interval-ms N] [--dry-run]
archagent brightness screen get
archagent brightness screen set PERCENT
archagent brightness screen up|down [PERCENT]
archagent brightness keyboard set PERCENT
archagent brightness keyboard up|down [STEPS]
archagent check [CONFIG]
archagent run [CONFIG] [--dry-run]
```

Для экрана проценты задаются от 0 до 100; шаг `up`/`down` по умолчанию равен 10%.
Для подсветки клавиатуры `set` задаёт абсолютное значение от 0 до 100 через системную
службу CoreBrightness. Для `up`/`down` можно передать от 1 до 16 шагов (по умолчанию
один); эти две относительные команды отправляют системные клавиши через System Events,
поэтому при первом запуске macOS может запросить разрешение «Универсальный доступ».
