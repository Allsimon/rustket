package io.github.sokolcloud.rustket.app

/** Guards over the main source set's composables, for screens no JVM test draws. */
object SourceGuard {
    /**
     * The composable functions under [root] that save state, themselves or through a call of
     * another such function, as names: `file#name` for a private one (calls in its file go to
     * it), the simple name otherwise (a public name shared by two functions counts as saving if
     * one does). Saving state needs a composition, so only composables are followed. The code is
     * formatted: a function's body is its line and the lines indented deeper.
     */
    fun savingFunctions(root: java.io.File): Pair<Set<String>, (java.io.File, String) -> String> {
        val primitives = listOf(
            "rememberSaveable", "Saver", "rememberTextFieldState", "SaveableStateRegistry", "SavedStateHandle",
            "registerProvider", "SaveableStateHolder",
        )
        val start = Regex("""^(\s*)((?:[\w@]+\s+)*)fun\s+(?:<[^>]*>\s*)?(?:[\w.]+\.)?(\w+)\s*\(""")
        val call = Regex("""\b(\w+)\s*[({]""")
        class Fn(val file: String, val name: String, val private: Boolean, val body: String)
        val funs = ArrayList<Fn>()
        root.walk().filter { it.isFile && it.extension == "kt" }.forEach { f ->
            val lines = stripComments(f.readText()).lines()
            for ((i, line) in lines.withIndex()) {
                val m = start.find(line) ?: continue
                var j = i - 1
                while (j >= 0 && lines[j].trim().startsWith("@") && "@Composable" !in lines[j]) j--
                if ("@Composable" !in line && (j < 0 || "@Composable" !in lines[j])) continue
                val indent = m.groupValues[1].length
                val body = StringBuilder(line.substring(m.range.last + 1))
                for (next in lines.drop(i + 1)) {
                    if (next.isNotBlank() && next.length - next.trimStart().length <= indent) break
                    body.append('\n').append(next)
                }
                funs += Fn(f.path, m.groupValues[3], "private" in m.groupValues[2], body.toString())
            }
        }
        val privates = funs.filter { it.private }.map { it.file to it.name }.toSet()
        val target = { file: java.io.File, name: String -> if ((file.path to name) in privates) "${file.path}#$name" else name }
        val saves = HashSet<String>()
        val callers = HashMap<String, MutableSet<String>>()
        for (fn in funs) {
            val me = if (fn.private) "${fn.file}#${fn.name}" else fn.name
            if (primitives.any { it in fn.body }) saves += me
            for (c in call.findAll(fn.body)) callers.getOrPut(target(java.io.File(fn.file), c.groupValues[1])) { HashSet() } += me
        }
        val queue = ArrayDeque(saves)
        while (queue.isNotEmpty()) {
            for (caller in callers[queue.removeFirst()].orEmpty()) if (saves.add(caller)) queue += caller
        }
        return saves to target
    }

    fun stripComments(text: String) = text.replace(Regex("""/\*[\s\S]*?\*/"""), "").replace(Regex("""//[^\n]*"""), "")
}
