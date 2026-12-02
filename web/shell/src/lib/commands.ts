// What the page tells the shell when a session starts: the commands the page
// handles itself (the shell lists them in `.help` and hands them back), and
// the keys, which `.help shortcuts` prints.

export const HOST_COMMANDS = [
  [".clear", "", "Clear the screen (also Ctrl+L)"],
  [".dataset", "?NAME?", "List the sample datasets, or load one in a fresh session"],
  [".export", "FORMAT", "Download the last result: csv, parquet, json or arrow"],
  [".files", "?add?", "List the files you can query by name; add picks some from your computer"],
  [".graph", "?QUERY|NAME? ?AS …? ?SIZE BY x? ?COLOR BY y? ?GROUP BY z?", "Draw the last result as a graph, by what it is (edges by src and dst or two id columns, nodes by id with the graph's edges among them, a hop's rings, a pattern's matches, or paths), or a query's, or a property graph's, its nodes sized and coloured by a column or an algorithm (.graph karate SIZE BY pagerank COLOR BY louvain); AS edges(x, y) says what the columns are, and .help graph lists every clause; the pane says what it was drawn as; click a node or an edge to select it (Shift+click adds a node) and the inspector shows its row, in a panel the view moves aside for so every node stays in reach; i moves to the inspector; / in the pane finds nodes (.find) and f fits the selection in view; GROUP BY z draws a disc for each group in place of its nodes (.graph karate GROUP BY club, .graph g GROUP BY louvain), and a double-click on a disc opens the group where it is (.expand group:N; again, or .collapse group:N, closes it); a large graph is drawn aggregated once it is laid out, a disc for each group of nodes, opened as the view zooms in (a in the pane, or .graph detail on|off, draws every node and edge instead); double-click a node, or press Enter with nodes selected, to add its neighbours (it runs .expand ID here; Shift adds up to 5,000; .graph echo off stops showing those commands); Esc clears the selection, then closes it"],
  [".history", "?N?", "Show the last N commands (default 20)"],
  [".share", "", "Copy a link that replays this session's commands"],
  [".tour", "", "Take the tour: five steps on the karate club, from PageRank to a drawing"],
];

// What `.help` says first: where to start, and how to draw a graph.
export const HELP_FIRST = [
  "New here? .tour runs a five-step tour, and .dataset loads a sample graph.",
  "Draw a graph: .graph karate draws a property graph, and .graph alone the last result.",
];

// Every key of the line editor (line-editor.ts); the e2e test checks the keys against it.
export const SHORTCUTS = `Enter            Run the line (a statement runs once it ends with ;)
Shift+Enter      Start a new line in what is typed
Up, Down         Go to the line above or below; past the first or last, step
                 through the history (kept in this browser)
Left, Right      Move a character (also Ctrl+B, Ctrl+F)
Home, End        Go to the start or end of the line (also Ctrl+A, Ctrl+E)
Backspace        Delete the character before the cursor (also Ctrl+H)
Delete           Delete the character at the cursor
Ctrl+U, Ctrl+K   Delete to the start or end of the line
Ctrl+W           Delete the word before the cursor
Tab, Shift+Tab   Move the focus out of the terminal, to the page's buttons
Ctrl+C           Copy the selection (also Cmd+C); with none, drop what is typed
Ctrl+L           Clear the screen`;

// Commands that only look: Share leaves them out.
export const LOOKS = /^\s*\.(help|tables|graphs|describe|functions|version|print|history|files|share|quit|exit|dataset)\b/;
