# Get started

This page takes you from nothing to your first transcript, without any technical steps.
It takes about 15 minutes, most of it waiting for downloads. You need a Windows laptop or
a Mac with an Apple processor (M1 or newer), and an internet connection for the downloads.
After that, Folio works without the internet.

Follow the part for your computer: [Windows](#on-windows) or [Mac](#on-a-mac).

If you are comfortable with a terminal, the [technical install guide](install.md) has more
detail, including how to check the downloads haven't been tampered with.

## On Windows

### 1. Download two files

Open the [latest Folio release](https://github.com/KindTechUK/folio/releases/latest). You
will see a page of release notes. Scroll down to the **Assets** list and click two files:

1. **Folio itself**: the file whose name ends in `x64-setup.exe`.
2. **The speech model**: `asr-parakeet-tdt-0.6b-v2.zip`. It's about 480 MB, so it can take a
   few minutes. Folio uses it to turn speech into text on your computer.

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

Folio opens. Next time, find it in the **Start** menu.

### 3. Add the speech model

Folio needs the speech model before it can transcribe. You add it once, and there's no need
to unzip it.

1. In Folio, click **Models & settings** at the bottom of the left-hand menu.
2. Folio looks in **Downloads** and says **Found in your Downloads:
   asr-parakeet-tdt-0.6b-v2.zip**. Click **Add speech model**.

If you saved the file somewhere else, click **Choose the file…** (or **Choose a different
file…**), find `asr-parakeet-tdt-0.6b-v2.zip` and click **Open**.

Folio checks the model is the genuine one before using it. After a moment, it says
**Speech model added**, and the model appears in the table marked **✓ verified**. You can
now delete the `.zip` file from Downloads; Folio has its own copy.

### 4. Make a test recording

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

### 5. Check it works without the internet

Folio never sends your recordings anywhere. You can see this for yourself:

1. Click the network, sound and battery icons at the bottom right of the screen (or press
   the Windows key and A together). Click **Airplane mode** so it's turned on.
2. Make another short recording, as in step 4. It works just the same.
3. Click **Airplane mode** again to turn it off.

## On a Mac

### 1. Download two files

Open the [latest Folio release](https://github.com/KindTechUK/folio/releases/latest). You
will see a page of release notes. Scroll down to the **Assets** list and click two files:

1. **Folio itself**: the file whose name ends in `aarch64.dmg`.
2. **The speech model**: `asr-parakeet-tdt-0.6b-v2.zip`. It's about 480 MB, so it can take a
   few minutes. Folio uses it to turn speech into text on your computer.

Both go to your **Downloads** folder.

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

Folio opens. Next time, open it from **Applications** as usual.

> **If your Mac says Folio is damaged.** Some early builds show **"Folio" is damaged and
> can't be opened** instead. The file isn't damaged; those builds weren't signed in the way
> macOS expects. Ask your IT support to follow the [technical install guide](install.md), or
> wait for the next release.

### 3. Add the speech model

Folio needs the speech model before it can transcribe. You add it once, and there's no need
to unzip it.

1. In Folio, click **Models & settings** at the bottom of the left-hand menu.
2. Folio looks in **Downloads** and says **Found in your Downloads:
   asr-parakeet-tdt-0.6b-v2.zip**. Click **Add speech model**.

If you saved the file somewhere else, click **Choose the file…** (or **Choose a different
file…**), find `asr-parakeet-tdt-0.6b-v2.zip` and click **Open**.

If Safari unzipped the file into a folder called `asr-parakeet-tdt-0.6b-v2`, that's fine:
Folio finds the folder in Downloads too.

Folio checks the model is the genuine one before using it. After a moment, it says
**Speech model added**, and the model appears in the table marked **✓ verified**. You can
now delete the `.zip` file from Downloads; Folio has its own copy.

### 4. Make a test recording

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

### 5. Check it works without the internet

1. Click the **Control Centre** icon at the top right of the screen and turn **Wi-Fi** off.
   If a network cable is plugged in, unplug it.
2. Make another short recording, as in step 4. It works just the same.
3. Turn **Wi-Fi** back on.

## If something goes wrong

**The model says "rejected".** On Windows, the folder you chose was probably one level too
high. Import again and choose the inner folder, the one with `manifest.json` and
`weights.bin` inside it.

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
