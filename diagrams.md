# Diagrams in md2ansi — a check document

md2ansi draws mermaid **in sub-pixels**: a real image with a transparent
background that live text is laid over. Supported are flowcharts
(`flowchart`, `graph`), states (`stateDiagram-v2`), sequences
(`sequenceDiagram`), entities (`erDiagram`), classes (`classDiagram`),
mindmaps (`mindmap`), git graphs (`gitGraph`), timelines (`timeline`),
journeys (`journey`), Gantt (`gantt`), kanban (`kanban`), packets
(`packet`), quadrants (`quadrantChart`), pies (`pie`), XY charts
(`xychart`), sankeys (`sankey`), radars (`radar-beta`), requirements
(`requirementDiagram`), block diagrams (`block-beta`), architecture
(`architecture-beta`), C4 (`C4Context` and friends), `info` banners, and
ZenUML (`zenuml`). This file exists to check it by eye: run
`md2ansi diagrams.md` — in terminals with image protocols (the graphics
protocol: kitty, Ghostty, WezTerm and kin; in iTerm2 pass `--graphics
image` and the picture arrives over OSC 1337 as line content) images turn
on by themselves where they can sit under the text; elsewhere diagrams are
drawn as a sub-cell dot matrix, and without color as line characters. In
`--tui` (kitty) the preview is drawn with placeholders over the live text
too. For comparison: `md2ansi --graphics none diagrams.md` and
`md2ansi --mermaid source diagrams.md` print the diagram source as is.
Scroll the document up and down: pictures ride with the lines and stay in
the history. The last section is broken on purpose: whatever md2ansi
cannot parse prints as the source — never as an error.

[Русская версия](diagrams.ru.md)

## Flow direction

```mermaid
flowchart TD
    A[Top to bottom] --> B[the default]
```

```mermaid
flowchart BT
    A[Bottom to top] --> B[against gravity]
```

```mermaid
flowchart LR
    A[Left] --> B[to right]
```

```mermaid
flowchart RL
    A[Right] --> B[to left]
```

## Every shape

```mermaid
flowchart TD
    a[Rectangle] --> b(Rounded)
    b --> c([Stadium])
    c --> d[[Subroutine]]
    d --> e[(Database)]
    e --> f((Circle))
    f --> g{Decision?}
    g --> h{{Hexagon}}
```

A shape in the new notation and a short word in a circle:

```mermaid
flowchart LR
    n@{ shape: stadium, label: "New notation" } --> m((OK))
```

## Line styles and tips

```mermaid
flowchart LR
    A --> B --- C -.-> D ==> E
```

Bidirectional and special tips:

```mermaid
flowchart LR
    A <--> B o--o C x--x D --o E
```

## Branching and merging

```mermaid
flowchart TD
    S([Start]) --> C{OK?}
    C -->|yes| P[Process]
    C -->|no| E([Error])
    P --> D[(Store)]
```

A merge: two branches arrive at one node.

```mermaid
flowchart TD
    A --> C
    B --> C
```

## Loops

Back edges run in their own lane outside the diagram:

```mermaid
flowchart TD
    A --> B
    B --> C
    C -->|back to the start| A
    B --> D
    D -->|again| B
```

A loop left to right:

```mermaid
flowchart LR
    A --> B
    B --> C
    C --> A
```

## Subgraphs

```mermaid
flowchart TB
    c1 --> a2
    subgraph one [First]
    a1 --> a2
    end
    subgraph two [Second]
    b1 --> b2
    end
    subgraph three [Third]
    c1 --> c2
    end
```

An edge crossing a subgraph boundary:

```mermaid
flowchart LR
    subgraph inner [Inside]
    A --> B
    end
    B --> C
    C -->|outside in| A
```

## Wraps and long labels

A two-line node and an edge label wrapped by words:

```mermaid
flowchart TD
    T[Test] -->|passes quickly| D[Deploy]
    D --> M[Monitor]
    M --> F[Fix]
    T -->|failed| F
```

A long label folds into lines between the nodes:

```mermaid
flowchart TD
    A[Start] -->|one two three four five six seven eight| B[End]
```

## Node lists

```mermaid
flowchart TD
    A & B --> C & D
    C --> E[Done]
```

## State diagrams

States as nodes, transitions as edges, a composite as a titled frame,
`<<choice>>` as a diamond:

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

## Sequence diagrams

Participants in columns with lifelines (repeated at the bottom), messages
as arrows with labels, `+`/`-` activations as bars on the lifeline, `Note`
as boxes, `loop`/`alt` as titled frames:

```mermaid
sequenceDiagram
    participant A as Alice
    participant B as Bob
    A->>+B: Hi, Bob!
    A->>+B: Can you hear me?
    B-->>-A: Yes, loud and clear!
    B-->>-A: Great!
    Note over A,B: Conversation complete
    loop Every day
        A->>B: Reminder
    end
```

## Entities and classes

ER: cardinality as text at the ends of a link, attributes as lines in the
box, a non-identifying link dashed:

```mermaid
erDiagram
    CUSTOMER ||--o{ ORDER : places
    CUSTOMER {
        string name PK
        string email
    }
    PERSON }|..|{ CAR : driver
```

Classes: inheritance as a triangle at the parent, composition as a
diamond, members as lines in the box, an annotation on the first line:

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

## Mindmaps

An indented tree: node shapes are read from the framing, nesting from the
indent:

```mermaid
mindmap
    root((world))
        Europe
            France
            Germany
        Asia
            Japan
```

## Git graphs

Branches as lanes, commits as dots, a merge as an arc from the branch:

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

## Timelines

Periods on the axis, events to the right, sections in bold:

```mermaid
timeline
    title History
    2002 : LinkedIn
    2004 : Facebook : Google
    section Now
    2020 : Robots : AI
```

## Journeys

Sections and tasks with a score (dots) and participants:

```mermaid
journey
    title My day
    section Morning
    Tea: 5: Me
    section Work
    Call: 3: Me, Colleague
    Code: 4: Me
```

## Gantt

Task bars on a time scale; tags change the fill, a milestone is a diamond:

```mermaid
gantt
    dateFormat YYYY-MM-DD
    title Launch plan
    section Work
    Plan :a1, 2024-01-01, 10d
    Launch :milestone, m1, 2024-01-11, 0d
    Critical :crit, after a1, 5d
    section Report
    Report :done, 2024-01-12, 3d
```

## Quadrants and pie

Points in the quadrants of the field and shares as bars:

```mermaid
quadrantChart
    title Campaigns
    x-axis Low reach --> High reach
    y-axis Low --> High
    quadrant-1 Grow
    TopLeft: [0.1, 0.9]
    BottomRight: [0.9, 0.1]
```

```mermaid
pie showData
    title Pets
    "Dogs" : 386
    "Cats" : 85
```

## XY chart, sankey and radar

```mermaid
xychart
    title Sales
    x-axis [Jan, Feb, Mar]
    y-axis "Revenue" 0 --> 10000
    bar [5000, 6000, 7500]
    line [4000, 6500, 7000]
```

```mermaid
sankey
    Grid,Industry,342
    Grid,Losses,56
```

```mermaid
radar-beta
    title Restaurants
    axis food[Food], service[Service]
    curve a[Restaurant A]{4, 3}
    curve b[Restaurant B]{3, 4}
    max 5
```

## Requirements

Requirements and elements as nodes with fields, links as edges with a type
and an arrow at the requirement:

```mermaid
requirementDiagram
    requirement req {
        id: 1
        text: test.
        risk: high
    }
    element e {
        type: sim
    }
    e - satisfies -> req
```

## Block diagrams

Blocks with shapes by framing, a nested `block:ID` as a frame; the graph
draws the links, the `columns` grid is not read by the engine:

```mermaid
block-beta
    columns 3
    a["A"] b c
    block:ID
        d e
    end
    a --> c
    a -- "label" --> d
```

## Architecture

Services and a junction, a group as a frame; the sides of connections are
the author's job, the layout is the engine's:

```mermaid
architecture-beta
    group api[API]
    service db[Database] in api
    service srv[Server]
    junction j
    db:L -- R:srv
    srv:B <--> T:j
```

## C4

People as stadiums, databases as cylinders, a boundary as a frame, `Rel`
as edges:

```mermaid
C4Context
    Person(u, "Client", "a human")
    Enterprise_Boundary(b, "Bank") {
        System(s, "Service", "core")
        SystemDb(db, "DB")
    }
    Rel(u, s, "Visits")
    BiRel(s, db, "Reads")
```

## Banner and ZenUML

`info` — a frame with centered text; ZenUML — messages as a sequence:

```mermaid
info
    Important notice
showInfo
```

```mermaid
zenuml
    Alice->Bob: Hi
    Bob->Alice: Hi!
    Alice>>Bob: Async
```

## What prints as the source — on purpose

Whatever md2ansi cannot parse prints as the source. A share with a
negative value — source:

```mermaid
pie title Pets
    "Dogs" : -386
```

An unclosed shape — source too:

```mermaid
flowchart TD
    A[Cut
```

A self-loop is forbidden:

```mermaid
graph TD
    A --> A
```

A broken sequence — source too:

```mermaid
sequenceDiagram
    loop once
        Alice->>Bob: no end
```

After this section diagrams draw again — the document continues.

```mermaid
flowchart LR
    Live[End of check] --> Healthy[Everything draws]
```
