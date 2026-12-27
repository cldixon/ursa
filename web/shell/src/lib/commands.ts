// What the page tells the shell when a session starts: the commands the page
// handles itself (the shell lists them in `.help` and hands them back), and
// the keys, which `.help shortcuts` prints.

export const HOST_COMMANDS = [
  [".clear", "", "Clear the screen (also Ctrl+L)"],
  // Hidden (HIDDEN_COMMANDS): .example's older name, which still works.
  [".dataset", "?NAME?", "List the examples, or run one in a fresh session"],
  [".example", "?NAME? ?N?", "List the examples, or run one in a fresh session; of a use case, query N, all or list"],
  [".export", "FORMAT", "Download the last result: csv, parquet, json or arrow"],
  [".files", "?add?", "List the files you can query by name; add picks some from your computer"],
  // Hidden (HIDDEN_COMMANDS): the page still runs it, for the graph view.
  [".graph", "?QUERY|NAME?", "Draw the last result, a query's or a property graph's as a graph"],
  [".history", "?N?", "Show the last N commands (default 20)"],
  [".share", "", "Copy a link that replays this session's commands"],
  [".tour", "", "Take the tour: four steps on the karate club, from PageRank to shortest paths"],
];

// Commands that run but are not offered: .help, completion and "did you mean"
// leave them out. .dataset, .example's older name. And the graph view's:
// .graph (above, the page's) and the explore commands the engine adds. The
// view still works, but it is the console's (ursa serve) to offer; Ursa Shell
// is the CLI in a page.
export const HIDDEN_COMMANDS = [".dataset", ".graph", ".find", ".expand", ".path", ".collapse", ".hide", ".show", ".pin", ".unpin", ".undo", ".redo"];

// What `.help` says first: where to start.
export const HELP_FIRST = [
  "New here? .tour runs a four-step tour, and .example lists the examples: .example pagerank runs one.",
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
export const LOOKS = /^\s*\.(help|tables|graphs|describe|functions|version|print|history|files|share|quit|exit|dataset|example)\b/;
