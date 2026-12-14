# Диаграммы в md2ansi — документ для проверки

[English version](diagrams.md)

md2ansi рисует mermaid **суб-пикселями**: настоящей картинкой с прозрачным
фоном, на которую ложится живой текст. Пока поддержаны блок-схемы
(`flowchart`, `graph`), состояния (`stateDiagram-v2`), последовательности
(`sequenceDiagram`), сущности (`erDiagram`), классы (`classDiagram`),
mind-карты (`mindmap`), git-графы (`gitGraph`), ленты времени (`timeline`),
карты пути (`journey`), Гант (`gantt`), канбан (`kanban`), пакеты
(`packet`), квадранты (`quadrantChart`), пироги (`pie`), XY-графики
(`xychart`), санки (`sankey`), радары (`radar-beta`), требования
(`requirementDiagram`), блочные диаграммы (`block-beta`), архитектуру
(`architecture-beta`), C4 (`C4Context` и родня), баннеры (`info`) и ZenUML
(`zenuml`). Файл собран, чтобы проверить это глазами: `md2ansi
diagrams.ru.md` — в терминалах с graphics protocol (kitty, Ghostty, WezTerm
и родственные) картинки включаются сами; в iTerm2 картинка включается
флагом `--graphics image` и идёт по OSC 1337 содержимым строк, а в
остальных терминалах схемы рисуются точками суб-сетки, без цвета — линиями
псевдографики. В `--tui` (в kitty) превью
тоже рисуется заполнителями поверх живого текста. Для сравнения: `md2ansi --graphics none diagrams.ru.md`
и `md2ansi --mermaid source diagrams.ru.md` — исходник схемы как есть.
Прокрутите документ вверх и вниз: картинки едут вместе со строками и видны
в истории. Последний раздел сломан намеренно: что не разобралось,
показывается исходником — никогда не ошибкой.

## Направление потока

```mermaid
flowchart TD
    A[Сверху вниз] --> B[по умолчанию]
```

```mermaid
flowchart BT
    A[Снизу вверх] --> B[против гравитации]
```

```mermaid
flowchart LR
    A[Слева] --> B[направо]
```

```mermaid
flowchart RL
    A[Справа] --> B[налево]
```

## Все фигуры

```mermaid
flowchart TD
    a[Прямоугольник] --> b(Скруглённый)
    b --> c([Стадион])
    c --> d[[Подпрограмма]]
    d --> e[(База данных)]
    e --> f((Круг))
    f --> g{Решение?}
    g --> h{{Шестиугольник}}
```

Фигура новой записью и короткое слово в круге:

```mermaid
flowchart LR
    n@{ shape: stadium, label: "Новая запись" } --> m((OK))
```

## Стили линий и наконечники

```mermaid
flowchart LR
    A --> B --- C -.-> D ==> E
```

Двусторонние и особые наконечники:

```mermaid
flowchart LR
    A <--> B o--o C x--x D --o E
```

## Развилки и слияния

```mermaid
flowchart TD
    S([Start]) --> C{OK?}
    C -->|yes| P[Process]
    C -->|no| E([Error])
    P --> D[(Store)]
```

Слияние: две ветви приходят в один узел.

```mermaid
flowchart TD
    A --> C
    B --> C
```

## Циклы

Обратные рёбра идут отдельной полосой за краем схемы:

```mermaid
flowchart TD
    A --> B
    B --> C
    C -->|назад к началу| A
    B --> D
    D -->|ещё раз| B
```

Цикл слева направо:

```mermaid
flowchart LR
    A --> B
    B --> C
    C --> A
```

## Подграфы

```mermaid
flowchart TB
    c1 --> a2
    subgraph one [Первый]
    a1 --> a2
    end
    subgraph two [Второй]
    b1 --> b2
    end
    subgraph three [Третий]
    c1 --> c2
    end
```

Ребро через границу подграфа:

```mermaid
flowchart LR
    subgraph inner [Внутри]
    A --> B
    end
    B --> C
    C -->|снаружи внутрь| A
```

## Переносы и длинные подписи

Узел в две строки и подпись ребра, переносимая по словам:

```mermaid
flowchart TD
    T[Тест] -->|успешно и быстро| D[Деплой]
    D --> M[Мониторинг]
    M --> F[Исправление]
    T -->|упало| F
```

Длинная подпись складывается в строки между узлами:

```mermaid
flowchart TD
    A[Начало] -->|одно два три четыре пять шесть семь восемь| B[Конец]
```

## Списки узлов

```mermaid
flowchart TD
    A & B --> C & D
    C --> E[Готово]
```

## Диаграммы состояний

Состояния узлами, переходы рёбрами, композит — рамкой с заголовком,
`<<choice>>` — ромбом:

```mermaid
stateDiagram-v2
    [*] --> Still
    Still --> Moving : start
    Moving --> Still : stop
    Moving --> Crash : hit
    Crash --> [*]

    state Active {
        [*] --> Idle
        Idle --> Busy : work
    }

    state check <<choice>>
    Still --> check : verify
    check --> Active : ok
```

## Диаграммы последовательностей

Участники в колонках с линиями жизни (внизу повторяются), сообщения —
стрелки с подписями, активации `+`/`-` — полосами на линии жизни, `Note` —
коробки, `loop`/`alt` — рамки с секциями:

```mermaid
sequenceDiagram
    participant A as Алиса
    participant B as Боб
    A->>+B: Привет, Боб!
    A->>+B: Слышите меня?
    B-->>-A: Да, слышу!
    B-->>-A: Отлично!
    Note over A,B: Диалог состоялся
    loop Каждый день
        A->>B: Напоминание
    end
```

## Сущности и классы

ER: кардинальность текстом у концов связи, атрибуты — строками в коробке,
не отождествляющая связь пунктиром:

```mermaid
erDiagram
    CUSTOMER ||--o{ ORDER : places
    CUSTOMER {
        string name PK
        string email
    }
    PERSON }|..|{ CAR : driver
```

Классы: наследование треугольником у родителя, композиция ромбом, члены —
строками в коробке, аннотация первой строкой:

```mermaid
classDiagram
    Shape <|-- Square
    Square *-- Line
    Line o-- Dot
    Customer "1" --> "*" Order : buys
    class BankAccount{
        +String owner
        +deposit(amount) bool
    }
```

## Mind-карты

Отступное дерево: фигуры узлов читаются по обрамлению, вложенность —
отступом:

```mermaid
mindmap
    root((мир))
        Европа
            Франция
            Германия
        Азия
            Япония
```

## Git-графы

Ветки — полосы, коммиты — кружки, слияние — дуга из ветки:

```mermaid
gitGraph
    commit id: "A"
    branch dev
    checkout dev
    commit tag: "v1"
    checkout main
    merge dev id: "M"
    commit
```

## Ленты времени

Периоды на оси, события справа, секции жирным:

```mermaid
timeline
    title История
    2002 : LinkedIn
    2004 : Facebook : Google
    section Теперь
    2020 : Роботы : ИИ
```

## Карты пути

Секции и задачи с оценкой (точки) и участниками:

```mermaid
journey
    title Мой день
    section Утро
    Чай: 5: Я
    section Работа
    Созвон: 3: Я, Коллега
    Код: 4: Я
```

## Гант

Полосы задач на шкале времени; теги меняют заливку, milestone — ромб:

```mermaid
gantt
    dateFormat YYYY-MM-DD
    title План запуска
    section Работа
    План :a1, 2024-01-01, 10d
    Запуск :milestone, m1, 2024-01-11, 0d
    Критичный :crit, after a1, 5d
    section Отчёт
    Отчёт :done, 2024-01-12, 3d
```

## Квадранты и пирог

Точки в четвертях поля и доли полосами:

```mermaid
quadrantChart
    title Кампании
    x-axis Охват низ --> Охват высок
    y-axis Низ --> Верх
    quadrant-1 Развить
    ВерхЛево: [0.1, 0.9]
    НизПраво: [0.9, 0.1]
```

```mermaid
pie showData
    title Питомцы
    "Собаки" : 386
    "Кошки" : 85
```

## XY-график, санки и радар

```mermaid
xychart
    title Продажи
    x-axis [янв, фев, мар]
    y-axis "Выручка" 0 --> 10000
    bar [5000, 6000, 7500]
    line [4000, 6500, 7000]
```

```mermaid
sankey
    Энергосеть,Промышленность,342
    Энергосеть,Потери,56
```

```mermaid
radar-beta
    title Рестораны
    axis food[Еда], service[Сервис]
    curve a[Ресторан А]{4, 3}
    curve b[Ресторан Б]{3, 4}
    max 5
```

## Требования

Требования и элементы — узлы с полями, связи — рёбра с типом и стрелкой у
требования:

```mermaid
requirementDiagram
    requirement req {
        id: 1
        text: тест.
        risk: high
    }
    element e {
        type: sim
    }
    e - satisfies -> req
```

## Блочные диаграммы

Блоки с фигурами по обрамлению, вложенный `block:ID` — рамка; связи рисует
граф, сетку `columns` движок не читает:

```mermaid
block-beta
    columns 3
    a["A"] b c
    block:ID
        d e
    end
    a --> c
    a -- "метка" --> d
```

## Архитектура

Сервисы и junction, группа — рамка; стороны соединений задаются автором,
раскладку делает движок:

```mermaid
architecture-beta
    group api[API]
    service db[База] in api
    service srv[Сервер]
    junction j
    db:L -- R:srv
    srv:B <--> T:j
```

## C4

Люди — стадионы, БД — цилиндры, граница — рамка, `Rel` — рёбра:

```mermaid
C4Context
    Person(u, "Клиент", "человек")
    Enterprise_Boundary(b, "Банк") {
        System(s, "Сервис", "ядро")
        SystemDb(db, "БД")
    }
    Rel(u, s, "Ходит")
    BiRel(s, db, "Читает")
```

## Баннер и ZenUML

`info` — рамка с текстом по центру; ZenUML — сообщения последовательностью:

```mermaid
info
    Важное объявление
showInfo
```

```mermaid
zenuml
    Alice->Bob: Привет
    Bob->Alice: Привет!
    Alice>>Bob: Асинхронно
```

## Что рисуется исходником — намеренно

Что md2ansi не разобрать, печатается исходником. Доля с отрицательным
значением — исходник:

```mermaid
pie title Питомцы
    "Собаки" : -386
```

Незакрытая фигура — тоже исходник:

```mermaid
flowchart TD
    A[Обрыв
```

Петля на себя запрещена:

```mermaid
graph TD
    A --> A
```

Сломанная последовательность — тоже исходник:

```mermaid
sequenceDiagram
    loop раз
        Alice->>Bob: без конца
```

После этого раздела схемы снова рисуются — документ продолжается.

```mermaid
flowchart LR
    Жив[Конец проверки] --> Здоров[Всё рисуется]
```
