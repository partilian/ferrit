# Ferrit

Ferrit is a small, fast database IDE for Oracle, PostgreSQL, MySQL, MariaDB and
SQLite: connect, write SQL, run it, look at the rows and at the schema. It is written in Rust with
[Tauri](https://tauri.app).

**[partilian.github.io/ferrit](https://partilian.github.io/ferrit/)** has a demo of sessions that
wait for each other, and the [user guide](https://partilian.github.io/ferrit/guide.html).

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/window-dark.png"><img src="docs/window-light.png" alt="The window of Ferrit: connections and tables on the left, a query in the editor and its rows below" width="800"></picture>

The shop in the picture is invented.

Ferrit is made for Windows 11. It is tested with PostgreSQL 19, MySQL 8.4,
MariaDB 11.8, Oracle Database 23.26 (the free edition) and SQLite. Older versions may differ.

## Start

1. Download the installer, `ferrit-<version>-x86_64-setup.exe`, from the
   [release page](https://github.com/partilian/ferrit/releases/latest) and start it. It needs
   no rights of an administrator.
2. Start Ferrit from the Start menu.
3. Click on the plus sign above the connections and enter your database.

Ferrit needs the WebView2 Runtime, which Windows 11 has. The program is not signed, so
Windows may warn about an unknown publisher. The release page shows the SHA-256 of the file;
compare it with `Get-FileHash <file>`. You can also [build](#build) the program yourself.

**Portable:** there is a zip file too. Unpack it anywhere and start `ferrit.exe`. The program is this
one file, so you can copy it alone. To keep connections, history and tabs next to it as well, for
example on a USB stick, create a folder named `ferrit-data` beside `ferrit.exe` before you start it.
Passwords always stay in Windows Credential Manager, so on another computer you type them again.

## Updates

Ferrit asks GitHub for a new version when it starts and once a day. If there is one, "Update to …"
appears at the bottom of the sidebar. Nothing is downloaded or changed until you click on it and
choose "Update and restart". Ferrit accepts only files that are signed with its own key. A copy from
the zip file tells you about the new version, and you replace it yourself.

The question goes to `github.com` and contains nothing about you or your databases, but like every
request it shows your IP address. Switch it off in the settings under "Updates".

## Remove

Use "Installed apps" in the Windows settings. With "Delete the application data" the uninstaller
also deletes connections, history, tabs and the saved passwords. A copy from the zip file: delete
its connections first, which deletes their passwords, then its folder,
`%APPDATA%\io.github.partilian.ferrit` and `%LOCALAPPDATA%\io.github.partilian.ferrit`. With a folder
`ferrit-data` everything is in there instead of the last two.

## What it does

- **Connections** in folders, with a color. The frame of the window has the color
  of the connection, so you always see where you are.
- **Passwords** are kept in Windows Credential Manager, or asked for every time.
- **Editor** with highlighting and completion of tables, columns, aliases and
  schemas. "Format" arranges statements and changes nothing but spaces.
- **Tabs**, each with a session and a transaction of its own: a long query in one
  does not hold up another. Their texts are still there after a restart.
- **Results** in a table that loads more rows as you scroll. Select cells and copy
  them with `Ctrl+C`.
- **Changing data** in the table: a double click opens a cell, and rows can be added, copied
  and deleted. All this is collected, and Ferrit shows the SQL before anything is saved.
- **Sort and filter** of the result: click on the name of a column, type into "Filter rows",
  or choose "Only rows with this value" in the menu of a cell. This works on the rows the
  table has loaded; if the query has more, Ferrit says so and "Load more" fetches them.
- **Menus** on the right mouse button: copy cells, also as `INSERT` statements, copy or insert
  the name of a table or column, open rows or DDL.
- **Export** of all rows of a query to Excel, CSV or JSON.
- **Plans** as a tree, with the share of every step. "Run and measure" adds the real
  rows and times and marks steps where the database expected something else.
- **Definitions** of tables, views, indexes, sequences, procedures, functions and
  packages: "DDL" in the tree opens the statements that create the object in a new tab.
- **Procedures and packages** of Oracle and MySQL with their parameters. "Call" writes a
  call for you to fill in. What a block prints with `DBMS_OUTPUT` is under Messages, and
  so are the errors with their lines if an Oracle object does not compile.
- **Sessions** of the server: what each one runs, since when, which locks it holds and who
  waits for whom. You can stop a statement or end a session; Ferrit asks first.
- **Comparison of two schemas**, also of different connections, with the lines that differ.
  "Open script" writes the statements that create what is missing.
- **Settings**: light or dark, the font for SQL and values, and your own keyboard shortcuts.
- **Snippets**: type `sel` or another short name and choose it, then go from one place to
  fill in to the next with `Tab`. You can change them and add your own.
- **Transactions**: with "Commit after every statement" switched off, changes wait
  for Commit or Rollback. Ferrit warns before it discards them.
- **Search** for tables, views and code in the shown schemas of all open connections.
  "Refresh" in the menu of a connection shows what has changed outside of Ferrit.
- **Choice of schemas**: the number at a connection, such as "3 of 12", opens a list where
  you choose which schemas are shown in the tree, the schema list and the completion.
  Hidden schemas still work in statements, and new ones are shown.
- **Schema tree** with tables and their columns, views, indexes, sequences,
  procedures, functions and packages.
- **History** of the last 10,000 statements with time, duration and errors.

| Keys | |
| --- | --- |
| `Ctrl+Enter` | Run the selection or the statement under the cursor |
| `F5` | Run all statements |
| `Ctrl+E` | Plan of the statement under the cursor |
| `Ctrl+.` | Cancel |
| `Ctrl+B` | Hide or show the sidebar |
| `Ctrl+K` | Search tables and code |
| `Ctrl+Shift+L` | Filter the rows of the result |
| `Enter` or `F2` on a cell | Change the value; then `Enter` goes down, `Tab` to the right, `Esc` undoes |
| `Insert`, `Delete` in the table | Add a row; mark the selected rows for deletion, or take that back |
| `Ctrl+Space` | Complete |
| `Ctrl+Shift+F` | Format the selection, or everything |
| `Ctrl+T`, `Ctrl+W`, `Ctrl+Shift+T` | New tab, close it, open the last closed one again |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | Next and previous tab |

These are the defaults. The settings have a list, "Keyboard shortcuts", where you can change those that
work in the whole window.

## Protection against mistakes

- Ferrit asks before an `UPDATE` or `DELETE` without `WHERE` and before `TRUNCATE`,
  on every connection.
- On a connection marked as production it also asks before statements that change the
  structure or the rights, such as `DROP`, `ALTER` and `GRANT`.
- A **read-only** connection runs only queries. Besides Ferrit's own check, SQLite
  opens the file read-only, and the other databases run every query in a read-only
  transaction, so a function that a query calls cannot write tables either. The
  exception is an Oracle function with an autonomous transaction.

Ferrit looks at the text of a statement. It cannot see what a function, a `DO` block or
dynamic SQL is going to do. Read-only is a protection against mistakes, not against
people: for that, give the database user only the rights it needs.

## Good to know

- The history contains the full text of statements, and the tabs are kept as plain text
  on this computer. If you type a password into a statement, it stays there until you
  press "Clear history" and delete it from the tab.
- Every tab that has run something holds a connection to the server, and the tree holds
  one more. Closing the tab frees it.
- An export reads the open query to its end instead of running it again. The table then
  keeps the rows it has; run the query again to scroll further.
- Excel gets numbers with up to 15 digits as numbers and longer ones as text, because
  it would change their last digits. CSV files have an empty field for NULL and `""`
  for an empty text.
- Encryption for PostgreSQL and MySQL is "If the server offers it" unless you change it. Only
  "Always, and check the certificate" makes sure who the server is.
- `${name}` in a snippet is a place to fill in. Snippets are kept on this computer for all
  connections.
- An export has all rows of the query in their original order, whatever the table is sorted
  or filtered by.
- PostgreSQL ends a whole transaction after an error. Ferrit says so instead of
  letting a Commit look like a success.
- PL/SQL blocks end with a line that contains only `/`, as in SQL*Plus.
- `COPY` with `STDIN` or `STDOUT` is not supported.

## Changing data

- It works when the query reads from one table and has its primary key in the result, on
  all databases. Which table and column a value comes from is told by the database itself, only
  for Oracle Ferrit reads it from the query. Otherwise a double click shows the value and the reason.
- "Review and save" shows one statement for each row: first the `DELETE`, then the `UPDATE`,
  then the `INSERT` statements. They run in one transaction, all or none.
- An `UPDATE` finds its row by the primary key **and** by the old values. If somebody else has
  changed them in the meantime, it changes no row, and Ferrit takes everything back.
  Columns of the type `FLOAT` in MySQL are left out of this check, because they cannot be
  compared exactly.
- If you have a transaction open, or "Commit after every statement" is switched off, the
  changes wait for Commit. After a Rollback the table shows the old values again.
- A `DELETE` finds its row only by the primary key, so it also deletes a row that somebody else
  has changed in the meantime. With `ON DELETE CASCADE` rows of other tables go too.
- In a new row, "default" means that the column is left out of the `INSERT`. After saving, the
  table shows the values that the database has given.
- Computed columns and binary values cannot be changed.

## Plans

| Database | Plan | Run and measure |
| --- | --- | --- |
| PostgreSQL | `EXPLAIN (FORMAT JSON)` | `EXPLAIN (ANALYZE, BUFFERS)` |
| MySQL | `EXPLAIN FORMAT=TREE`, before 8.0.18 `FORMAT=JSON` | `EXPLAIN ANALYZE`, from 8.0.18, only queries |
| MariaDB | `EXPLAIN FORMAT=JSON` | `ANALYZE FORMAT=JSON`, only queries |
| Oracle | `EXPLAIN PLAN` and `DBMS_XPLAN` | with `STATISTICS_LEVEL = ALL`; queries, `INSERT`, `UPDATE`, `DELETE`, `MERGE` |
| SQLite | `EXPLAIN QUERY PLAN` | not possible |

**Measuring runs the statement.** Ferrit asks first if it changes something and rolls the
changes back, inside your own transaction too. Until then the statement holds its locks,
and used numbers of sequences stay used. The rows and times of a step are those of all
its runs together. In PostgreSQL and Oracle parallel workers add up, so a step can take
longer than the whole statement.

## Sessions

| Database | Where from | What it needs |
| --- | --- | --- |
| PostgreSQL | `pg_stat_activity`, `pg_locks` | the role `pg_read_all_stats` to see what others do |
| MySQL, MariaDB | `processlist`, `innodb_trx`, `sys.innodb_lock_waits` | the right `PROCESS` and access to `sys` |
| Oracle | `V$SESSION`, `V$LOCKED_OBJECT` | the right to read them, such as `SELECT_CATALOG_ROLE` |

The list is refreshed every 5 seconds while its tab is shown. Those who hold up others are at
the top, with those who wait below them. Your own tabs are in the list too, as the program
"Ferrit". Read-only connections show the list but do not stop anything. What you stop is
noted in the history.

## Comparison of schemas

- Ferrit compares the definitions of tables, views, sequences, procedures, functions and
  packages. Indexes, constraints, triggers and comments belong to their table. The data is
  not compared.
- The name of the schema does not count as a difference, nor do the next number of a table and
  the definer in MySQL and the storage settings in Oracle.
- The comparison changes nothing. The script creates what is missing on the right and
  replaces views and code where the database can do that. Tables that differ and objects
  that are only on the right are named in comments, because changing or dropping them could
  lose data. **Read the script before you run it.** The name of the schema is replaced in the
  text, so a table alias with the same name would be replaced too.
- Every definition is asked for one by one. With a distant server and many tables that
  takes a while; "Stop" ends it.

## Definitions

- PostgreSQL has no command for tables and sequences, so Ferrit puts these together from
  the catalog, with constraints, indexes, triggers, partitions and comments. Owner,
  privileges, row security, statistics and replication settings are left out.
- Oracle's come from `DBMS_METADATA`. For objects of other users that needs the role
  `SELECT_CATALOG_ROLE`; without it Ferrit shows the text of procedures and packages from
  `ALL_SOURCE`.
- MySQL's come from `SHOW CREATE`.

## MySQL and MariaDB

- `DELIMITER` lines work, but Ferrit does not need them: it finds the end of a procedure
  by itself.
- With "Commit after every statement" switched off, a transaction begins with the first
  statement that is not a plain query. A query that calls a function which writes is
  committed at once. `CREATE`, `ALTER` and `DROP` commit the open transaction, that is how
  these databases work.
- Of a procedure that returns several results Ferrit shows the first.
- `LOAD DATA LOCAL` is not supported.

## Oracle

Ferrit needs the 64-bit
[Oracle Instant Client](https://www.oracle.com/database/technologies/instant-client/winx64-64-downloads.html)
("Basic" or "Basic Light"). Unpack it and choose its folder in the settings, or add
the folder to `PATH`. Enter host, port and service, or leave the host empty and enter
a name from `tnsnames.ora`. A name that is not in that file is noticed only after a minute or
more, because the client also looks for a server of that name.

- Rows can be changed in the result of a plain query: `SELECT` columns `FROM` one table, with or
  without `WHERE` and `ORDER BY`. Oracle does not tell where the values of a result come from, so
  Ferrit reads it from the text of the query. After `DISTINCT`, `GROUP BY` or a join it refuses.
- Changes of `LONG` columns are saved without a check whether somebody else has changed the value.
- Columns of the types `JSON` and `VECTOR` are read as texts. The query then runs inside another
  one, so `FOR UPDATE` and two columns of the same name do not work with them.
- Measuring a plan needs the right to read `V$SESSION`, `V$SQL`, `V$SQL_PLAN_STATISTICS_ALL` and
  `V$PARAMETER`, such as the role `SELECT_CATALOG_ROLE`. Without it nothing runs. Ferrit fetches
  all rows of a query and adds a comment to its text, so that Oracle counts this run by itself.
  What an autonomous transaction has written stays.
- Oracle may prepare two joins and choose one while the statement runs. The tree shows only the
  chosen one, or in a plan that is not measured the expected one.
- A read-only connection cannot read a table in the first seconds after it was created or altered
  (`ORA-01466`). That is how read-only transactions work in Oracle.
- The code of packages of `SYS` comes from `ALL_SOURCE`. The bodies of most are wrapped, and only
  some users may see them.

## Build

You need Rust, Node.js and a C compiler, for example MinGW-w64 from
[WinLibs](https://winlibs.com) for the Rust toolchain `x86_64-pc-windows-gnu`.

```powershell
.\build-release.ps1
```

The program is then `target\release\ferrit.exe` and needs no other file. With the GNU toolchain
Microsoft's `WebView2Loader.dll` cannot be linked into it, so Ferrit carries this file inside and
writes it into its data folder when it starts.

`.\package.ps1` packs the program with the licenses of all libraries into `target\package`: the zip
file, the installer, and `latest.json`, where installed copies look for updates. Tauri downloads
NSIS for the installer. The script signs it with the key in `%USERPROFILE%\.ferrit\update.key`, or in the
file that `$env:FERRIT_KEY` names. For a copy of your own, make a key with
`ui\node_modules\.bin\tauri signer generate` and put its public half and your address into
`app\tauri.conf.json`. `tools\news.txt` is what the update window shows.

`ferrit.exe --data=<folder>` keeps everything but the passwords in another folder, like `ferrit-data`.

Tests: `cargo test` and `npm --prefix ui test`. The tests of the PostgreSQL driver need a server they may write
to and are skipped without it:

```powershell
$env:FERRIT_TEST_PG = 'localhost:5432:postgres:password'; cargo test -p ferrit-postgres
```

The driver for MySQL has tests against a small stand-in for the server, and tests that need a
real MySQL or MariaDB. Use a server you can throw away: they replace databases with names such
as `ferrit_types` and `ferrit_locks`, and leave them there.

```powershell
$env:FERRIT_TEST_MYSQL = 'localhost:3306:root:password'; cargo test -p ferrit-mysql
```

Those of the Oracle driver need Oracle Instant Client, and a database you can throw away. The file
has five lines: host, port, service, user and password. What the tests create begins with `FERRIT_`
and is dropped again, and so is anything of the user that already has such a name.

```powershell
$env:FERRIT_TEST_ORACLE_CLIENT = 'C:\instantclient_23_0'; $env:FERRIT_TEST_ORACLE = 'C:\oracle.txt'; cargo test -p ferrit-oracle
```

GitHub runs the tests after every push to `main` and for every pull request, with real servers for
PostgreSQL, MySQL and MariaDB, and builds the program. Those for Oracle are run by hand.

## Code

| Folder | Contents |
| --- | --- |
| `crates/driver` | What a driver has to offer, and the division of scripts into statements |
| `crates/mysql`, `oracle`, `postgres`, `sqlite` | One driver each |
| `crates/core` | Connections, sessions, export, history, settings, passwords |
| `app` | The Tauri window and its commands |
| `ui` | The interface in TypeScript with CodeMirror |

A new database is a new driver crate and one line in `crates/core/src/lib.rs`.

## License

GPL-2.0-or-later
