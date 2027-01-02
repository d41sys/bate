// Answers JSON lines on standard input with JSON lines on standard output, so that Bate's
// Ghidra workplace can drive one headless Ghidra. Each request is {"id": n, "op": "...", ...}; the
// answer is "BATE> " and {"id": n, "result": ...} or {"id": n, "error": "..."}. Ghidra's own log
// shares standard output, which is why the answers have the prefix.
//@category Bate

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;

import com.google.gson.*;

import ghidra.app.decompiler.*;
import ghidra.app.script.GhidraScript;
import ghidra.app.util.importer.ProgramLoader;
import ghidra.app.util.opinion.LoadException;
import ghidra.app.util.opinion.LoadResults;
import ghidra.framework.model.DomainFile;
import ghidra.program.model.address.*;
import ghidra.program.model.data.StringDataInstance;
import ghidra.program.model.listing.*;
import ghidra.program.model.symbol.*;
import ghidra.program.util.DefinedDataIterator;

public class BateServer extends GhidraScript {
	private static final Gson GSON = new Gson();
	private static final int MOST_STRINGS = 20000;

	private final Map<String, Program> programs = new HashMap<>();
	private final Map<String, DecompInterface> decompilers = new HashMap<>();

	@Override
	protected void run() throws Exception {
		BufferedReader in =
			new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
		try {
			say(Map.of("ready", true));
			String line;
			while ((line = in.readLine()) != null) {
				if (line.isBlank()) {
					continue;
				}
				Map<String, Object> answer = new LinkedHashMap<>();
				JsonElement id = null;
				try {
					JsonElement parsed = JsonParser.parseString(line);
					if (!parsed.isJsonObject()) {
						throw new IllegalArgumentException("request must be a JSON object");
					}
					JsonObject request = parsed.getAsJsonObject();
					id = request.get("id");
					answer.put("id", id);
					JsonElement opElem = request.get("op");
					if (opElem == null || !opElem.isJsonPrimitive()
							|| !opElem.getAsJsonPrimitive().isString()) {
						throw new IllegalArgumentException("missing or non-string op");
					}
					answer.put("result", handle(opElem.getAsString(), request));
				}
				catch (Exception e) {
					if (!answer.containsKey("id")) {
						answer.put("id", id);
					}
					answer.put("error", e.getMessage() != null ? e.getMessage() : e.toString());
				}
				say(answer);
			}
		}
		finally {
			for (DecompInterface d : decompilers.values()) {
				try {
					d.dispose();
				}
				catch (Exception ignored) {
				}
			}
			decompilers.clear();
			for (Program p : programs.values()) {
				try {
					p.release(this);
				}
				catch (Exception ignored) {
				}
			}
			programs.clear();
		}
	}

	private void say(Object what) {
		System.out.println("BATE> " + GSON.toJson(what));
		System.out.flush();
	}

	private static String text(JsonObject r, String key) {
		JsonElement e = r.get(key);
		if (e == null || e.isJsonNull()) {
			return null;
		}
		if (!e.isJsonPrimitive() || !e.getAsJsonPrimitive().isString()) {
			throw new IllegalArgumentException(key + " must be a string");
		}
		return e.getAsString();
	}

	private Object handle(String op, JsonObject r) throws Exception {
		switch (op) {
			case "programs":
				return programNames();
			case "import":
				return importBinary(text(r, "path"));
			case "functions":
				return functions(program(text(r, "program")));
			case "strings":
				return strings(program(text(r, "program")));
			case "imports":
				return imports(program(text(r, "program")));
			case "decompile":
				return decompile(program(text(r, "program")), text(r, "function"));
			case "refs":
				return refs(program(text(r, "program")), text(r, "target"));
			case "rename":
				return rename(program(text(r, "program")), text(r, "function"), text(r, "name"));
			case "comment":
				return comment(program(text(r, "program")), text(r, "function"),
					text(r, "address"), text(r, "text"));
			default:
				throw new IllegalArgumentException("unknown op " + op);
		}
	}

	private Program program(String name) throws Exception {
		Program p = programs.get(name);
		if (p == null) {
			DomainFile file = name == null ? null : getProjectRootFolder().getFile(name);
			if (file == null) {
				throw new IllegalArgumentException("there is no binary " + name);
			}
			p = (Program) file.getDomainObject(this, true, false, monitor);
			programs.put(name, p);
		}
		return p;
	}

	private List<String> programNames() {
		List<String> names = new ArrayList<>();
		for (DomainFile f : getProjectRootFolder().getFiles()) {
			if (Program.class.isAssignableFrom(f.getDomainObjectClass())) {
				names.add(f.getName());
			}
		}
		Collections.sort(names);
		return names;
	}

	private Object importBinary(String path) throws Exception {
		if (path == null || path.isEmpty()) {
			throw new IllegalArgumentException("path is required");
		}
		Program p;
		try (LoadResults<Program> loaded = ProgramLoader.builder()
				.source(new File(path)).project(state.getProject()).monitor(monitor).load()) {
			loaded.save(monitor);
			p = loaded.getPrimaryDomainObject(this);
		}
		catch (LoadException e) {
			throw new IllegalArgumentException(
				"Ghidra cannot read " + path + " as a program: " + e.getMessage());
		}
		boolean kept = false;
		try {
			// With no program of its own, the script is not in a transaction: analysis needs one.
			int tx = p.startTransaction("analyse");
			boolean ok = false;
			try {
				analyzeAll(p);
				ok = true;
			}
			finally {
				p.endTransaction(tx, ok);
			}
			p.save("analysed by Bate", monitor);
			Program prev = programs.put(p.getName(), p);
			if (prev != null && prev != p) {
				DecompInterface oldDecomp = decompilers.remove(p.getName());
				if (oldDecomp != null) {
					oldDecomp.dispose();
				}
				prev.release(this);
			}
			kept = true;
		}
		finally {
			if (!kept) {
				p.release(this);
			}
		}
		return Map.of("program", p.getName(), "functions",
			p.getFunctionManager().getFunctionCount());
	}

	private static String where(Address a) {
		return a == null ? "" : a.toString();
	}

	private Object functions(Program p) {
		List<Map<String, Object>> out = new ArrayList<>();
		for (Function f : p.getFunctionManager().getFunctions(true)) {
			Map<String, Object> m = new LinkedHashMap<>();
			m.put("address", where(f.getEntryPoint()));
			m.put("name", f.getName());
			m.put("size", f.getBody().getNumAddresses());
			m.put("source", f.getSymbol().getSource().toString());
			out.add(m);
		}
		return out;
	}

	private Object strings(Program p) {
		List<Map<String, Object>> out = new ArrayList<>();
		for (Data d : DefinedDataIterator.byDataInstance(p, StringDataInstance::isString)) {
			StringDataInstance s = StringDataInstance.getStringDataInstance(d);
			out.add(Map.of("address", where(d.getAddress()), "value", s.getStringValue() == null
					? "" : s.getStringValue()));
			if (out.size() >= MOST_STRINGS) {
				break;
			}
		}
		return out;
	}

	private Object imports(Program p) {
		List<Map<String, Object>> out = new ArrayList<>();
		ExternalManager em = p.getExternalManager();
		for (String library : em.getExternalLibraryNames()) {
			ExternalLocationIterator it = em.getExternalLocations(library);
			while (it.hasNext()) {
				ExternalLocation loc = it.next();
				String label = loc.getLabel();
				out.add(Map.of(
					"library", library == null ? "" : library,
					"name", label == null ? "" : label,
					"address", where(loc.getAddress())));
			}
		}
		return out;
	}

	/** The function called `what`, or null. Asked before `what` is read as an address: "add" is one too. */
	private Function named(Program p, String what) {
		for (Function f : p.getFunctionManager().getFunctions(true)) {
			if (f.getName().equals(what)) {
				return f;
			}
		}
		return null;
	}

	private Address address(Program p, String what) {
		try {
			return p.getAddressFactory().getAddress(what);
		}
		catch (Exception e) {
			return null;
		}
	}

	private Function function(Program p, String what) {
		if (what == null || what.isEmpty()) {
			throw new IllegalArgumentException("function is required");
		}
		Function f = named(p, what);
		Address a = f == null ? address(p, what) : null;
		if (a != null) {
			f = p.getFunctionManager().getFunctionContaining(a);
		}
		if (f != null) {
			return f;
		}
		throw new IllegalArgumentException("there is no function " + what);
	}

	private List<Map<String, Object>> comments(Program p, Function f) {
		List<Map<String, Object>> out = new ArrayList<>();
		Listing listing = p.getListing();
		AddressIterator it = listing.getCommentAddressIterator(f.getBody(), true);
		while (it.hasNext()) {
			Address a = it.next();
			for (CommentType kind : CommentType.values()) {
				String c = listing.getComment(kind, a);
				if (c != null) {
					out.add(Map.of("address", where(a), "kind", kind.name().toLowerCase(), "text", c));
				}
			}
		}
		return out;
	}

	private Object decompile(Program p, String what) throws Exception {
		Function f = function(p, what);
		DecompInterface ifc = decompilers.get(p.getName());
		if (ifc == null) {
			ifc = new DecompInterface();
			if (!ifc.openProgram(p)) {
				String msg = ifc.getLastMessage();
				ifc.dispose();
				throw new IllegalStateException(
					"the decompiler does not start: " + msg);
			}
			decompilers.put(p.getName(), ifc);
		}
		DecompileResults res = ifc.decompileFunction(f, 60, monitor);
		if (res == null || !res.decompileCompleted()) {
			throw new IllegalStateException(
				"cannot decompile " + f.getName() + ": "
					+ (res == null ? "no results" : res.getErrorMessage()));
		}
		DecompiledFunction df = res.getDecompiledFunction();
		String cCode = df == null ? null : df.getC();
		if (cCode == null) {
			throw new IllegalStateException(
				"cannot decompile " + f.getName() + ": decompiler produced no C output");
		}
		Map<String, Object> m = new LinkedHashMap<>();
		m.put("address", where(f.getEntryPoint()));
		m.put("name", f.getName());
		m.put("signature", f.getPrototypeString(false, false));
		m.put("code", cCode);
		m.put("comments", comments(p, f));
		return m;
	}

	private Object refs(Program p, String what) {
		if (what == null || what.isEmpty()) {
			throw new IllegalArgumentException("target is required");
		}
		Function f = named(p, what);
		Address a = f == null ? address(p, what) : f.getEntryPoint();
		if (a == null) {
			throw new IllegalArgumentException("there is no function " + what);
		}
		List<Map<String, Object>> out = new ArrayList<>();
		for (Reference ref : p.getReferenceManager().getReferencesTo(a)) {
			Function in = p.getFunctionManager().getFunctionContaining(ref.getFromAddress());
			Map<String, Object> m = new LinkedHashMap<>();
			m.put("from", where(ref.getFromAddress()));
			m.put("function", in == null ? "" : in.getName());
			m.put("type", ref.getReferenceType().getName());
			out.add(m);
		}
		return out;
	}

	private Object rename(Program p, String what, String name) throws Exception {
		if (name == null || name.isEmpty()) {
			throw new IllegalArgumentException("name is required");
		}
		Function f = function(p, what);
		String before = f.getName();
		int tx = p.startTransaction("rename " + before);
		boolean ok = false;
		try {
			f.setName(name, SourceType.USER_DEFINED);
			ok = true;
		}
		finally {
			p.endTransaction(tx, ok);
		}
		p.save("renamed by Bate", monitor);
		return Map.of("address", where(f.getEntryPoint()), "was", before, "name", f.getName());
	}

	private Object comment(Program p, String what, String address, String text) throws Exception {
		if (text == null) {
			throw new IllegalArgumentException("text is required");
		}
		Function f = function(p, what);
		Address a = address == null ? f.getEntryPoint() : p.getAddressFactory().getAddress(address);
		if (a == null || !f.getBody().contains(a)) {
			throw new IllegalArgumentException(address + " is not in " + f.getName());
		}
		int tx = p.startTransaction("comment " + f.getName());
		boolean ok = false;
		try {
			// A comment at the entry heads the function; elsewhere it stands above its line.
			p.getListing().setComment(a,
				a.equals(f.getEntryPoint()) ? CommentType.PLATE : CommentType.PRE,
				text.isEmpty() ? null : text);
			ok = true;
		}
		finally {
			p.endTransaction(tx, ok);
		}
		p.save("commented by Bate", monitor);
		return Map.of("address", where(a), "function", f.getName());
	}
}
