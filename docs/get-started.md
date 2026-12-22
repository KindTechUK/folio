# Get started

This page takes you from nothing to your first transcript, without any technical steps.
It takes about 15 minutes, most of it waiting for the download. You need a Windows laptop or
a Mac with an Apple processor (M1 or newer), and an internet connection for the download.
After that, Folio works without the internet.

Each Folio release has two installers for each kind of computer. Start with the full one: it
includes the speech model Folio uses to turn speech into text, so Folio can transcribe as soon
as it's installed. The app-only one is for [updating Folio](#updating-folio).

| Computer | Full installer: start here | App only: for updates |
| --- | --- | --- |
| Windows 10 or 11 | ends in `x64-setup.exe`, about 520 MB | ends in `x64-setup_app-only.exe`, about 9 MB |
| Mac with Apple silicon | ends in `aarch64.dmg`, about 520 MB | ends in `aarch64_app-only.dmg`, about 12 MB |
| Linux | ends in `amd64.AppImage` or `amd64.deb` | ends in `amd64_app-only.AppImage` or `amd64_app-only.deb` |

Follow the part for your computer: [Windows](#on-windows) or [Mac](#on-a-mac). For Linux, see
the [technical install guide](install.md).

If you are comfortable with a terminal, the [technical install guide](install.md) has more
detail, including how to check the downloads haven't been tampered with.

## On Windows

### 1. Download Folio

Open the [latest Folio release](https://github.com/KindTechUK/folio/releases/latest). You
will see a page of release notes. Scroll down to the **Assets** list and click the file whose
name ends in `x64-setup.exe` (not the one ending in `_app-only.exe`). It's about 520 MB,
because it includes the speech model, so it can take a few minutes.

Your browser may stop the Folio download and say the file **isn't commonly downloaded**.
That's because Folio is new and not yet signed with a certificate. To keep it, open the
browser's list of downloads, point at the Folio file, click the **…** menu and choose
**Keep**. If it then asks again, click **Show more**, then **Keep anyway**.

### 2. Install Folio

1. Open your **Downloads** folder and double-click the Folio file ending in `x64-setup.exe`.
2. A blue box may say **Windows protected your PC**. Windows shows this for any app it
   doesn't recognise yet; Folio's installer isn't signed yet. Click **More info**. Check
   that the app's name starts with `Folio_`, then click **Run anyway**.
3. If Windows asks whether to allow the app to make changes, click **Yes**.
4. The installer opens. Click **Next**, then **Install**. On the last screen, leave
   **Run Folio** ticked and click **Finish**.

Folio opens, with its speech model ready. Next time, find it in the **Start** menu.

### 3. Make a test recording

Use made-up words for this test, not a real conversation.

1. Click **Record** in the left-hand menu, then **Start recording**.
2. Read this out loud at a normal pace:

    > This is a practice recording for Folio. My name is Sam Taylor. We are talking about
    > a made-up housing case at 14 Elm Road. The tenant reported a leak in the kitchen on
    > the third of March, and the landlord replied two weeks later.

    The words appear on screen a few seconds after you say them.

3. Click **Stop and create transcript**.

After a short wait, the transcript opens. It should match what you read, perhaps with a
small mistake or two. Folio's text is always a draft for a person to check, which is why
you can correct any word. Your recording and transcript are saved on this computer only:
find them later under **Transcripts**.

### 4. Check it works without the internet

Folio never sends your recordings anywhere. You can see this for yourself:

1. Click the network, sound and battery icons at the bottom right of the screen (or press
   the Windows key and A together). Click **Airplane mode** so it's turned on.
2. Make another short recording, as in step 3. It works just the same.
3. Click **Airplane mode** again to turn it off.

## On a Mac

### 1. Download Folio

Open the [latest Folio release](https://github.com/KindTechUK/folio/releases/latest). You
will see a page of release notes. Scroll down to the **Assets** list and click the file whose
name ends in `aarch64.dmg` (not the one ending in `_app-only.dmg`). It's about 520 MB,
because it includes the speech model, so it can take a few minutes. It goes to your
**Downloads** folder.

### 2. Install Folio

1. Open **Downloads** and double-click the Folio file ending in `aarch64.dmg`. A window opens
   showing Folio and an **Applications** folder.
2. Drag **Folio** onto **Applications**. When it has copied, close the window.
3. Open **Applications** and double-click **Folio**. Your Mac says Apple could not verify
   Folio and offers **Done** or **Move to Bin**. Click **Done**. Macs show this for apps that
   aren't registered with Apple yet.
4. Open **System Settings**, then **Privacy & Security**. Scroll down to the message saying
   Folio was blocked, and click **Open Anyway**. Enter your Mac password if asked, then
   click **Open Anyway** again.

Folio opens, with its speech model ready. Next time, open it from **Applications** as usual.

> **If your Mac says Folio is damaged.** Some early builds show **"Folio" is damaged and
> can't be opened** instead. The file isn't damaged; those builds weren't signed in the way
> macOS expects. Ask your IT support to follow the [technical install guide](install.md), or
> wait for the next release.

### 3. Make a test recording

Use made-up words for this test, not a real conversation.

1. Click **Record** in the left-hand menu, then **Start recording**. The first time, your
   Mac asks whether Folio may use the microphone. Click **Allow**.
2. Read this out loud at a normal pace:

    > This is a practice recording for Folio. My name is Sam Taylor. We are talking about
    > a made-up housing case at 14 Elm Road. The tenant reported a leak in the kitchen on
    > the third of March, and the landlord replied two weeks later.

    The words appear on screen a few seconds after you say them.

3. Click **Stop and create transcript**.

After a short wait, the transcript opens. It should match what you read, perhaps with a
small mistake or two. Folio's text is always a draft for a person to check, which is why
you can correct any word. Your recording and transcript are saved on this computer only:
find them later under **Transcripts**.

### 4. Check it works without the internet

1. Click the **Control Centre** icon at the top right of the screen and turn **Wi-Fi** off.
   If a network cable is plugged in, unplug it.
2. Make another short recording, as in step 3. It works just the same.
3. Turn **Wi-Fi** back on.

## Recording without opening Folio

While Folio is running, you can start, pause and stop a recording from whatever app you're in.

- **The Folio icon.** On Windows it's in the taskbar corner, by the clock (click the **^** there
  if you can't see it). On a Mac it's in the menu bar at the top of the screen. If the menu bar is
  full, macOS may hide it behind a **«** at the left of the icons there: click the **«** to show
  it. Click the Folio icon, then **Start recording**. While Folio records, the icon shows a red
  dot, and the time is in its menu.
- **The shortcut.** Press **Ctrl+Alt+R** on Windows, or **Control-Option-R** on a Mac, to start
  recording. Press it again to stop and create the transcript.
- **The tab on the edge of the screen.** It's there while Folio records and you're in another
  app. Click it to pause, to stop, or to go back to Folio.
- **Right-clicking Folio.** Right-click Folio's button in the taskbar on Windows, or its icon in
  the Dock on a Mac, then choose **Start recording**. While Folio records, the same menu offers
  **Pause** (or **Resume**) and **Stop and create transcript**, and on a Mac it shows the time.
  **Import recordings…** there opens Folio with the file chooser open. On Windows this works
  even when Folio isn't open, if it's pinned to the taskbar: **Start recording** opens Folio and
  starts.

Tell everyone present that you are recording, as you would with Folio open.

You can close Folio's window while it records: the recording carries on, and Folio tells you so.
Choosing **Quit Folio…** asks first.

To change the shortcut, or to have Folio open when you sign in, go to **Models & settings** and
find **Recording from anywhere**. If another app already uses the shortcut, Folio says so there.
On Windows, closing the window when you're not recording quits Folio, unless you choose to keep
it in the tray.

This isn't available on Linux.

## Finding a transcript

Type in the search box on **Transcripts**. Folio searches the transcripts' names, the words said in
them and your notes, on this computer. Each transcript it finds shows where the first match is,
such as **At 0:19**, and how many matches there are. Click **Open** to go there: **Find & replace**
opens with your words in it.

## Choosing the microphone

On **Record**, choose one in the **Microphone** list. **System default** uses the microphone chosen
in Windows or macOS settings. Folio remembers your choice, and recording from the Folio icon or with
the shortcut uses it too.

If the microphone you chose isn't connected when you record, or is unplugged while you record,
Folio records with the system default and says so.

## Deleting old recordings

Recordings take space: an hour is about 115 MB. Folio can delete the audio of recordings made in
Folio once they're old enough. In **Models & settings**, find **Deleting recordings** and choose how
old they may get. Their transcripts and your notes stay, but you can't play them or record more
into them. Files you imported are never deleted this way.

If some recordings are older than that already, Folio asks before deleting them. After that, it
deletes old recordings when it starts and once a day while it runs. In **Transcripts**, the Audio
of a deleted recording shows **Deleted**.

## Teaching Folio names and terms

Folio may write a name or a term the way it sounds, such as "Ocafor" for Okafor. You can tell it
how to write that word in every new transcript. Transcripts you already have don't change.

- **From a transcript.** Open **Find & replace**, find the word as Folio wrote it, and type how
  it should be written. Turn on **Whole word** (and leave **Match case** off), tick **Also fix in
  future transcripts**, then press **Replace all**.
- **On the Vocabulary page.** Fill in **Folio hears** and **Write it as**, then press **Add**.
  Your fixes are listed there, with where you added each one, and **Remove** takes one out.

Folio matches whole words and ignores capital letters, so "ocafor" also fixes "Ocafor".

If your IT team installed a vocabulary for your organisation, the Vocabulary page lists it too.
You can't change those fixes, but one of your own for the same words wins. **Export…** saves
your fixes as a file that your IT team can install for everyone. **Import…** adds the fixes in
such a file to yours.

## Updating Folio

Folio keeps its speech model when you update it, so the smaller app-only installer is enough:
the file ending in `x64-setup_app-only.exe` on Windows, or `aarch64_app-only.dmg` on a Mac.
Install it the same way as in step 2. When a release changes the speech model, its release
notes say so: then use the full installer instead.

## If Folio asks for its speech model

Folio asks for it if it was installed with the app-only file on a computer that didn't
already have Folio. Install the full file over it, or add the model on its own:

1. From the [latest Folio release](https://github.com/KindTechUK/folio/releases/latest),
   download `asr-parakeet-tdt-0.6b-v2.zip`. There's no need to unzip it.
2. In Folio, click **Models & settings** at the bottom of the left-hand menu.
3. Click **Choose the file…**. Go to **Downloads**, click `asr-parakeet-tdt-0.6b-v2.zip`
   and click **Open**.

If Safari unzipped the file into a folder called `asr-parakeet-tdt-0.6b-v2`, right-click
that folder and choose **Compress "asr-parakeet-tdt-0.6b-v2"**, then choose the `.zip` it
makes.

Folio checks the model is the genuine one before using it. After a moment, it says
**Speech model added**. You can then delete the `.zip` file; Folio has its own copy.

## If something goes wrong

**Folio says it couldn't add the model.** Folio adds a model only once it has checked that
it's the genuine one, and it gives the reason when it can't. Download the file again and
choose it again. If that doesn't help, ask in the discussions (below), quoting the reason.

**Recording says it can't use the microphone.**

- **Windows:** open **Settings**, then **Privacy & security**, then **Microphone**. Turn on
  **Microphone access** and **Let desktop apps access your microphone**, then try again. If
  they are turned off and you can't change them, your organisation controls this: ask your
  IT support.
- **Mac:** open **System Settings**, then **Privacy & Security**, then **Microphone**, and
  turn on **Folio**. Then quit Folio and open it again.

**The Folio installer won't run at all (Windows).** Some Windows laptops are in **S mode**,
which only allows apps from the Microsoft Store. Your IT support can tell you whether yours
is.

**A yellow message says the drive is not confirmed encrypted.** Folio warns you when it
can't confirm that your computer's drive is encrypted. Encryption protects recordings if the
laptop is lost or stolen. Ask your IT support whether BitLocker (Windows) or FileVault (Mac)
is turned on.

**Something else.** Ask in the
[Folio discussions](https://github.com/KindTechUK/uk-open-data/discussions), saying what you
clicked and what you saw. Please don't include anything from a real recording.
