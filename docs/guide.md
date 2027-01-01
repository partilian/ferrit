# Ferrit user guide

Ferrit is a small, fast database IDE for Windows: you connect, write SQL, look at the
rows, and find out what the database is doing.

This guide installs it, makes the first connection, and goes through everything you can
do. The shop on the screens is invented.

- [Install](#install)
- [Connect](#connect)
- [Look around](#look-around)
- [Write and run SQL](#write-and-run-sql)
- [Work with the result](#work-with-the-result)
- [Change values](#change-values)
- [Add and delete rows](#add-and-delete-rows)
- [Export](#export)
- [Transactions](#transactions)
- [Protection against mistakes](#protection-against-mistakes)
- [Why is it slow?](#why-is-it-slow)
- [How was it created?](#how-was-it-created)
- [Who waits for whom?](#who-waits-for-whom)
- [Compare two schemas](#compare-two-schemas)
- [Snippets](#snippets)
- [History and settings](#history-and-settings)
- [Keys](#keys)
- [About each database](#about-each-database)
- [Where your data is](#where-your-data-is)
- [Build it from Git](#build-it-from-git)
- [Update and remove](#update-and-remove)
- [Troubleshooting](#troubleshooting)
- [What it cannot do](#what-it-cannot-do)

## Install

You need Windows 11, 64-bit. Rights of an administrator are not needed.

**1. Download and install.** Take the installer from the
[release page](https://github.com/partilian/ferrit/releases/latest), or use PowerShell.

```
Invoke-WebRequest https://github.com/partilian/ferrit/releases/download/v1.3.0/ferrit-1.3.0-x86_64-setup.exe -OutFile ferrit-setup.exe
Get-FileHash ferrit-setup.exe
.\ferrit-setup.exe
```

The release page shows the SHA-256 of the file. It has to be the same as the one from
`Get-FileHash`.

The installer has no certificate, so Windows may warn about an unknown publisher.

**2. Start it** from the Start menu.

**Portable, without installation:** the release page has a zip file too. Unpack it anywhere and start
`ferrit.exe`. The program is this one file, so you can copy it alone.

To keep your connections, history and tabs next to the program as well, for example on a USB stick:

1. Close Ferrit.
2. Create a folder named `ferrit-data` beside `ferrit.exe`.
3. Start Ferrit. It begins with an empty list, because connections from before are not copied.

Passwords always stay in Windows, so on another computer you type them again.

## Connect

Click on the plus sign above the connections.

![The form for a new connection](images/connect.png)

| Field | What to enter |
|---|---|
| Host, Port | An empty port is the usual one of the database |
| Database | For Oracle the service, for SQLite a file that exists |
| Password | Kept in Windows Credential Manager. With "Ask for the password every time" it is not kept |
| Encryption | "If the server offers it" does not check who the server is. Only "Always, and check the certificate" does |
| Folder | Connections with the same folder are listed together |
| Color | The frame of the window has this color while you work with the connection |
| This is a production database | Red, more questions, and changes wait for Commit |
| Read-only | Ferrit runs only queries |
| Commit after every statement | Switched off, changes wait for Commit or Rollback |

"Test connection" tries it without saving. Then save, and open the connection with a
double click in the list.

You can have several connections open. The line at the top says where you are, and for
production it says so in red.

## Look around

The tree on the left has the schemas of the database with their tables, views, indexes,
sequences, procedures, functions and packages. Open a table to see its columns. A double
click on a table shows its first rows, and the right mouse button has everything else.

**Choose the schemas.** The number at a connection, such as "3 of 5", opens a list of all
schemas. What you switch off disappears from the tree, from the schema list at the top and
from the completion. It still works in statements, and new schemas are always shown.

![The list of schemas with two of them switched off](images/schemas.png)

**Search.** `Ctrl+K` looks for tables, views and code in the shown schemas of all open
connections.

![Everything with "order" in its name, in two connections](images/search.png)

**Refresh.** Ferrit notices what you change in it. For the changes of others, choose
"Refresh" at the connection.

`Ctrl+B` hides the sidebar when you need the room.

## Write and run SQL

`Ctrl+Enter` runs the statement under the cursor, or what you have selected. `F5` runs all
statements one after another and stops at the first error.

![A query and its rows](images/query.png)

- **Completion** opens while you type, or with `Ctrl+Space`. After `o.` it offers the columns
  of the table that `o` stands for.
- **Format** arranges the statements and changes nothing but spaces.
- **Cancel** with `Ctrl+.` stops the statement on the server.
- **Messages** has the answers and the errors, with the line of the statement.

![Completion of the columns of a table with an alias](images/completion.png)

**Tabs.** Each tab has a session and a transaction of its own, so a long query in one does not
hold up another. Open one with `Ctrl+T`. The texts are still there after a restart, and
`Ctrl+Shift+T` brings back a tab that you have closed.

A tab connects with the first statement it runs, and holds that connection until you close
it. On a server with few connections, close the tabs you do not need.

## Work with the result

Ferrit reads the first 500 rows, and more as you scroll. The number is in the settings.

- **Select** cells with the mouse, or with `Shift` and the arrow keys. `Ctrl+C` copies them for a
  spreadsheet.
- **A long value** opens completely with "Show value" in the menu of the right mouse button.
- **Sort** with a click on the name of a column: rising, falling, and back.
- **Filter** with a text in "Filter rows", or with the right mouse button: "Only rows with this
  value" and "Without this value".
- **Copy as INSERT** makes statements out of the selected cells. If the query reads more than one
  table, put in the name of the table yourself.

![Rows with "gift", sorted by the total, and the menu of a cell](images/filter.png)

Sort and filter know only the rows that are loaded. If the query has more, Ferrit says so,
and "Load more" fetches up to 200,000 at a time.

## Change values

A double click on a cell opens it. Type the new value and press `Enter`; `Esc` leaves the old one.
Changed cells are yellow, and nothing is saved yet.

![Two changed values, not saved yet](images/changes.png)

**Review and save** shows the statements first. Read them, then save.

![The UPDATE statements before they run](images/review.png)

- All changes are saved together or not at all.
- Every statement finds its row by the primary key and by the old value. If somebody else was
  faster, Ferrit saves nothing and says so. Run the query again to see what is there now.
- With "Commit after every statement" switched off, the changes wait for Commit. After a
  Rollback the table shows the old values again.
- After saving, the table shows what the database has made of your values, for example
  `99.00` for `99`.

The right mouse button has more: "Edit in a window" for long texts, "Set to NULL", and "Undo this
change". With the keyboard, `Enter` or `F2` opens a cell and `Tab` goes to the next one.

**It does not open?** Then Ferrit shows the value and the reason. The query has to read from
one table, and the primary key has to be in the result. `SELECT *` from a table with a primary key
always works. Views, joins, computed columns and binary values cannot be changed here. In
Oracle the query has to be plain: `SELECT` columns `FROM` one table, with or without `WHERE` and
`ORDER BY`.

## Add and delete rows

**A new row:** click on the plus sign above the table, or press `Insert`. It stands at the top, in
green. Fill in what you know. Where it says "default", the database decides, which is what you
want for most numbers in a primary key. "Duplicate row" in the menu of the right mouse button
begins with a copy.

**Delete:** mark one or more rows and press `Delete`, or choose it in the menu. The rows are only
crossed out, and `Delete` takes it back.

![A new row, a changed value and a row to delete](images/rows.png)

Nothing has happened in the database yet. **Review and save** shows the statements for
everything together, with your changed values too.

![The statements for all three](images/rows-review.png)

- They run together or not at all. If one of them fails, everything stays as it was, and your
  changes are still in the table.
- Deletions come first, so a new row can use a name that a deleted one had.
- After saving, the table shows the new row as the database has stored it, with its number.
- If other tables are set up with `ON DELETE CASCADE`, their rows that belong to a deleted one go
  too. Ferrit reminds you of that.
- A deletion finds its row by the primary key only. Unlike a changed value, it does not check
  whether somebody else has changed the row in the meantime.

## Export

The arrow at the top saves **all** rows of the query, not only those you see, and in the order
of the database.

![The choice of the file format](images/export.png)

Excel gets numbers with up to 15 digits as numbers, and longer ones as text, because it would
change their last digits. In CSV an empty field is NULL and `""` is an empty text.

The export reads the open query to its end. After it the table keeps the rows it has; run
the query again to scroll further.

## Transactions

With "Commit after every statement" switched off, the first change opens a transaction. The tab
says "not committed", and the changes wait for **Commit** or **Rollback** at the top. Ferrit
asks before it throws them away with a tab, a connection or the window.

Remember that an open transaction holds its locks. If you go to lunch, others may wait.

- PostgreSQL ends the whole transaction after an error. Then only a rollback helps, and Ferrit
  says so.
- MySQL, MariaDB and Oracle commit when you create, change or drop a table. That is how these
  databases work.

## Protection against mistakes

![Ferrit asks before a DELETE without WHERE](images/confirm.png)

- Ferrit asks before an `UPDATE` or `DELETE` without `WHERE` and before `TRUNCATE`, on every
  connection.
- On production it also asks before `DROP`, `ALTER`, `GRANT` and other changes to the structure
  or the rights.
- A read-only connection runs only queries, and the server refuses changes too.

Ferrit reads the text of a statement. It cannot see what a function, a `DO` block or dynamic
SQL is going to do. This protects you from mistakes, not from people: for that, give the
database user only the rights it needs.

## Why is it slow?

Put the cursor on a statement and press `Ctrl+E`. Nothing runs: the database says how it
**would** run the statement, and what it expects.

**Run and measure** runs the statement and adds the real rows and times. The share in the
last column shows where the time goes. Click on a step for its details.

![A measured plan: more than half of the time is one step](images/plan.png)

Look for two things: a step with a large share, and a remark such as "50 times more rows than
expected". The second one often means that the statistics of a table are old.

Measuring a change runs it and its triggers, and then rolls it back. Ferrit asks first. Until
then it holds its locks, and used numbers of sequences stay used.

| Database | Plan | Run and measure |
|---|---|---|
| PostgreSQL | yes | yes |
| MySQL, MariaDB | yes | only queries; MySQL from 8.0.18 |
| Oracle | yes | queries, `INSERT`, `UPDATE`, `DELETE`, `MERGE`; needs a role |
| SQLite | yes, without costs | not possible |

In Oracle, measuring needs the role `SELECT_CATALOG_ROLE` or a similar right, because the counters
are in system views. Ferrit checks this before it runs anything. It reads all rows of a query, so
a very large result takes its time. If a trigger or function writes in an autonomous transaction,
that part stays.

## How was it created?

Choose "Open DDL" at an object. The statements that create it open in a new tab, with the
indexes, constraints, triggers and comments of a table.

![The statements that create a table](images/ddl.png)

PostgreSQL has no command for this, so Ferrit puts tables together from the catalog. Owner,
privileges and row security are left out.

**Procedures and packages** of Oracle and MySQL show their parameters in the tree. "Call" writes
a call into a new tab for you to fill in. What a block prints with `DBMS_OUTPUT` is under
Messages, and so are the errors if an object does not compile.

## Who waits for whom?

"Sessions" at the bottom of the sidebar shows what the server is doing. Those who hold up others
are at the top, and those who wait stand below them.

![Session 100 waits for session 98](images/sessions.png)

Here session 98 has changed an order and not committed. It does nothing any more, but it
holds the lock, and the nightly report waits.

1. Click on the session to see its statement, its locks and how long its transaction is open.
2. Find out who it belongs to. Often a commit in a forgotten window is all it takes.
3. **Stop statement** ends only what a session runs now. A session that holds a lock and does
   nothing has no statement to stop.
4. **End session** closes its connection and rolls its transaction back.

Ferrit asks before both, and writes them into the history. Read-only connections show the
list, but stop nothing. The list is refreshed every 5 seconds. Your own tabs are in it too, as
the program "Ferrit".

| Database | What you need to see everything |
|---|---|
| PostgreSQL | the role `pg_read_all_stats` |
| MySQL, MariaDB | the right `PROCESS`, and access to the schema `sys` |
| Oracle | the right to read `V$SESSION`, such as the role `SELECT_CATALOG_ROLE` |

## Compare two schemas

Choose "Compare" at a schema, or "Compare schemas" at the bottom. Pick the two sides and
click on "Compare". They can be on different servers, but have to be the same kind of database.

![The table orders is different on staging](images/compare.png)

Lines with a minus are only on the left, lines with a plus only on the right. The comparison
changes nothing and does not look at the data.

**Open script** writes statements that bring the right side closer to the left:

- What is missing on the right is created.
- Views and code that differ are replaced, where the database can do that.
- Tables that differ, and objects that are only on the right, are named in comments. Changing or
  dropping them could lose data, so that stays your decision.

Read the script before you run it. If the schemas have different names, Ferrit replaces the
name in the text, and a table alias with the same name would be replaced too.

## Snippets

Type `sel`, `cnt`, `upd` or another short name in the editor and choose it from the
suggestions. `Tab` goes from one place to fill in to the next.

![The list of snippets](images/snippets.png)

"Snippets" at the bottom of the sidebar has the list. Add your own there; if you have selected
a statement before, it is already filled in. `${table}` is a place to fill in, and places with
the same name are filled in together.

```
SELECT ${column}, count(*) FROM ${table} GROUP BY ${column};
```

## History and settings

**History** has the last 10,000 statements with their time, duration and errors. Search in it, and
put a statement back into the editor with "Insert".

The sign with the two sliders opens the **settings**: light or dark, the font and its size, the
number of rows that are read at once, the folder of the Oracle client, and the keyboard shortcuts.

The list of fonts has all fonts on your computer whose letters have the same width. The font counts
for the editor, the table, plans and definitions; the size only for the editor.

## Keys

| Keys | |
|---|---|
| `Ctrl+Enter` | Run the selection or the statement under the cursor |
| `F5` | Run all statements |
| `Ctrl+E` | Plan of the statement under the cursor |
| `Ctrl+.` | Cancel |
| `Ctrl+Space` | Complete |
| `Ctrl+Shift+F` | Format the selection, or everything |
| `Ctrl+K` | Search tables and code |
| `Ctrl+Shift+L` | Filter the rows of the result |
| `Enter`, `F2` | Change the marked cell |
| `Insert`, `Delete` | Add a row, mark rows for deletion |
| `Ctrl+B` | Hide or show the sidebar |
| `Ctrl+T`, `Ctrl+W` | New tab, close it |
| `Ctrl+Shift+T` | Open the last closed tab again |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | Next and previous tab |

**Other keys.** Open "Keyboard shortcuts" in the settings, click on the keys of an action and press
the ones you want. `Backspace` removes them, `Esc` leaves them as they were, and "Reset" brings the
default back. Nothing changes until you press "Save".

![The list of keyboard shortcuts in the settings](images/keys.png)

- Use `Ctrl` or `Alt` with another key, or one of the keys `F1` to `F24`. `Ctrl+Alt` does not work,
  because it is `AltGr` on many keyboards.
- Ferrit says so if the keys belong to another action, or to the editor, such as `Ctrl+C`.
- `Ctrl+Space` and the keys of the table, such as `F2` and `Insert`, cannot be changed.

## About each database

Ferrit is tested with PostgreSQL 19, MySQL 8.4, MariaDB 11.8, Oracle Database 23.26 (the free
edition) and SQLite. Older versions may differ.

**PostgreSQL:** `COPY` with `STDIN` or `STDOUT` is not supported.

**SQLite** opens files that exist, and does not create new ones. There are no sessions to show.

**Oracle** needs the 64-bit
[Oracle Instant Client](https://www.oracle.com/database/technologies/instant-client/winx64-64-downloads.html),
"Basic" or "Basic Light". Unpack it and choose its folder in the settings. Enter host, port and
service, or leave the host empty and enter a name from `tnsnames.ora`. PL/SQL blocks end with a
line that contains only `/`, as in SQL*Plus. A read-only connection cannot read a table in the first
seconds after it was created or altered (`ORA-01466`); try again a little later.

**MySQL and MariaDB:** `DELIMITER` lines work, but you do not need them. Of a procedure with several results Ferrit shows the first one. With "Commit after
every statement" switched off, a query that calls a function which writes is committed at once.

If you try an older version, [say how it went](https://github.com/partilian/ferrit/issues). That
helps, also when everything works.

## Where your data is

| What | Where |
|---|---|
| Connections, history, snippets, settings | `%APPDATA%\io.github.partilian.ferrit` |
| Texts of the tabs | `%LOCALAPPDATA%\io.github.partilian.ferrit` |
| Passwords | Windows Credential Manager |

If there is a folder `ferrit-data` next to a portable `ferrit.exe`, everything but the passwords is in
that folder.

The history and the tabs are plain text. If you type a password into a statement, it stays there
until you clear the history and delete it from the tab.

## Build it from Git

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and a C compiler, for example
MinGW-w64 from [WinLibs](https://winlibs.com) for the Rust toolchain `x86_64-pc-windows-gnu`.

```
git clone https://github.com/partilian/ferrit
cd ferrit
.\build-release.ps1
```

The program is then `target\release\ferrit.exe`. The
[README](https://github.com/partilian/ferrit#build) says how to run the tests and what is in
which folder.

## Update and remove

**Update:** Ferrit asks GitHub for a new version when it starts and once a day. If there is one,
"Update to …" appears at the bottom of the sidebar. Click on it to see what is new, and choose
"Update and restart". Before that, Ferrit asks about open transactions and changes that are not saved.
Connections, tabs and history stay. Other windows of Ferrit have to be closed first.

![The window that offers an update, with an invented version](images/update.png)

- "Check now" in the settings asks at once.
- To switch the question off, untick "Ask GitHub for a new version at the start and once a day" in
  the settings. The request contains nothing about you or your databases, but GitHub sees
  your IP address, as with every page you open there.
- Ferrit installs only files that are signed with its own key.
- A copy from the zip file only tells you about the new version. Close Ferrit and unpack the new
  files over the old ones.
- Version 0.6.1 and older do not know about updates: install the new version yourself. It finds your
  connections. The old folder can be deleted.

**Remove:** open "Installed apps" in the Windows settings and uninstall Ferrit. With "Delete the
application data" it also deletes your connections, history, tabs and saved passwords.
For a copy from the zip file, first delete your connections in Ferrit, which deletes their passwords
too. Then close it, and delete its folder and the two folders from
[Where your data is](#where-your-data-is), or `ferrit-data` if you have created it.

## Troubleshooting

**The program does not start.** Ferrit needs the
[WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/), which Windows 11
has. If Windows says that `WebView2Loader.dll` was not found, you have version 1.1.0 or older: it
needs this file from the zip file next to it. Newer versions are a single file.

**"No connection could be made because the target machine actively refused it".** Nothing listens at
this host and port. Check both, and whether the server accepts connections from other computers.

**The password is wrong, but it was right before.** Choose "Edit" at the connection and enter the new one. An
empty field means that the saved password stays.

**A table is missing in the tree.** Look at the number at the connection: its schema may be switched
off. If somebody else has just created the table, choose "Refresh".

**"Nothing was committed: a statement of this transaction failed".** PostgreSQL has given up the
transaction. Roll back and run the statements again.

**The table stops at some row.** Its query was closed, for example by an export or a plan. Run it
again.

**"Oracle Instant Client was not found".** Choose its folder in the settings. It has to be the 64-bit
version.

**Connecting to Oracle takes a minute and fails.** The name is probably not in `tnsnames.ora`.
Check it, or enter host, port and service instead.

Something else? [Report it](https://github.com/partilian/ferrit/issues), and leave out names
and data that you do not want to make public.

## What it cannot do

- Run on macOS or Linux. The code is written with them in mind, but nobody has tried.
- Connect through an SSH tunnel. Open the tunnel yourself and connect to `localhost`.
