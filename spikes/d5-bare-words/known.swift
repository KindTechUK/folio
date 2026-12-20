// Prints each stdin word the macOS English spell checker knows, one per line.
// Used by fuzzy.py's F1 guard (with /usr/share/dict/words, which is from 1934
// and lacks words such as "okay").
import AppKit
let checker = NSSpellChecker.shared
while let line = readLine() {
    let word = line.trimmingCharacters(in: .whitespaces)
    if word.isEmpty { continue }
    let miss = checker.checkSpelling(of: word, startingAt: 0, language: "en", wrap: false, inSpellDocumentWithTag: 0, wordCount: nil)
    if miss.location == NSNotFound { print(word) }
}
