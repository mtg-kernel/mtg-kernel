const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true });
const kernel = "b10699af92d264783ad3d8ecb7188afb8c5f13ce";
export const MODULE_SHA256 = "4de1e8b88b5d885e5fffe3ecb1c1bd25cf2a790e3d8ebf02bd33eaa409c2f509";
export const MODULE_BYTES = 34_015_138;
export const BOT_SHA256 = "605b2e78701db20eb122b6eb8e0feaa3a8287ed4e42b072f474775a8e45f16dd";
export const BOT_BYTES = 741_960;
const featureContract = "1f894f0dcaaeb4e5ac0233e3f39d866c0dddca494f1afc8152107bded0551a4d";
const featureEncoding = "4c592d136a74240f40b12c638203ab1758ed3cd63748ab7cd2788a60a78850a3";
const embeddingRows = 193;
const embeddingDim = 16;
const modelConfig = {
  schema_version: 5,
  model_architecture_version: "kernel-policy-value-net-8",
  feature_schema_version: "actor-relative-v5-python-4",
  feature_registry_version: "rust-observation-v5-action-v5-registry-4",
  feature_contract_digest: "bcc808186e40a1ad6aec679d8a386631cb1226379366a632603f0beb95b47396",
  feature_encoding_digest: "918e57a0796807e84310026de48d30b500813ef37d939462ea85b7255a39111c",
  card_vocab_size: 65537,
  card_embedding_dim: embeddingDim,
  hidden_dim: 64,
  state_dim: 219,
  object_feature_dim: 98,
  edge_feature_dim: 41,
  action_feature_dim: 195,
  object_group_count: 20,
  action_ref_feature_dim: 25,
};
const sourceFiles = [
  ["python/mtg_kernel_rl/phase1_fresh_initialization_v1.py", 26405, "085b991857294a2c26acd15196fc01ba8f79100de067a62fd3559cf73c66645b"],
  ["python/mtg_kernel_rl/model.py", 20428, "2e3e830d4212b8c8f8085861b2508c49a6d7192b9621cef087dd396e22d12c59"],
  ["python/mtg_kernel_rl/features.py", 150666, "5d82f5b87a6819076c903390230015da456f914828890d9c5384af410f21be1c"],
  ["python/mtg_kernel_rl/determinism.py", 13208, "45bd3ad1efb8b3ecb697961655fa51ce8e23efd2b11b3ecee8f7ef9bd29c4f35"],
  ["python/mtg_kernel_rl/common_model_snapshot_v1.py", 51597, "603d4e2353ca987dac6a20e6403e6e8bb7f3dca2de8f81a6ed6115dc0cd4f44f"],
  ["python/mtg_kernel_rl/features_v7.py", 180550, "73640fb49a1bb0b2e7e2ab115324cf01ec504d5f4d255c3f700c84c169324777"],
  ["data/flat_policy_v4/feature_contract_v4.json", 3517, "1773672b4f82306222111ce4219be63062a164330624a2b92638b2d23fb65d88"],
  ["data/cards_v1.json", 138186, "ef738001c373076039f211582f5fd07b11903788e70641ec7e23c84ba4f69b14"],
].map(([path, bytes, sha256]) => ({path, bytes, sha256}));

async function sha256(bytes) {
  return Array.from(
    new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)),
    byte => byte.toString(16).padStart(2, "0"),
  ).join("");
}

function sortedJSON(value) {
  if (typeof value === "bigint") return value.toString();
  if (Array.isArray(value)) return "[" + value.map(sortedJSON).join(",") + "]";
  if (value && typeof value === "object") {
    return "{" + Object.keys(value).sort().map(key => JSON.stringify(key) + ":" + sortedJSON(value[key])).join(",") + "}";
  }
  return JSON.stringify(value);
}

function concat(chunks) {
  const data = new Uint8Array(chunks.reduce((size, chunk) => size + chunk.byteLength, 0));
  let offset = 0;
  for (const chunk of chunks) {
    data.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return data;
}

function be(value, width) {
  const data = new Uint8Array(width);
  if (width === 4) new DataView(data.buffer).setUint32(0, value);
  else new DataView(data.buffer).setBigUint64(0, BigInt(value));
  return data;
}

// Keep the spectator pin independent of the human player's model.
export const PLAY_BOT_SHA256 = "9afbb26ba74bf1c4ec61e9fd215b75ee236c33faaad27bd39cb6f34f13ab3387";

async function leanFiles(lean, player = false) {
  const expected = player ? PLAY_BOT_SHA256 : BOT_SHA256;
  if (lean.byteLength !== BOT_BYTES || await sha256(lean) !== expected) {
    throw new Error(player ? "Basilisk 4 weights differ from the verified export" : "Basilisk 3 weights differ from the verified export");
  }
  const layout = [
    ["card_embedding.weight", [modelConfig.card_vocab_size, embeddingDim]],
    ...[
      ["object_encoder", 114, 64],
      ["edge_encoder", 169, 64],
      ["node_update", 128, 64],
      ["state_encoder", 1499, 64],
      ["action_ref_encoder", 89, 64],
      ["action_encoder", 259, 64],
      ["scorer", 128, 1],
      ["value_head", 64, 1],
    ].flatMap(([name, input, output]) => [
      [name + ".0.weight", [64, input]], [name + ".0.bias", [64]],
      [name + ".2.weight", [output, 64]], [name + ".2.bias", [output]],
    ]),
  ];
  const kept = embeddingRows * embeddingDim * 4;
  const omitted = (modelConfig.card_vocab_size - embeddingRows) * embeddingDim * 4;
  const payload = concat([lean.subarray(0, kept), new Uint8Array(omitted), lean.subarray(kept)]);
  const named = [];
  let offset = 0;
  const parameters = await Promise.all(layout.map(async ([name, shape], ordinal) => {
    const elements = shape.reduce((a, b) => a * b, 1);
    const byte_offset = offset;
    const byte_count = elements * 4;
    offset += byte_count;
    const bytes = payload.subarray(byte_offset, offset);
    const nameBytes = encoder.encode(name);
    named.push(be(nameBytes.byteLength, 4), nameBytes, be(shape.length, 4));
    named.push(...shape.map(dimension => be(dimension, 8)), be(elements, 8), bytes);
    return { ordinal, name, shape, byte_offset, byte_count, sha256: await sha256(bytes) };
  }));
  if (offset !== payload.byteLength) throw new Error("Basilisk 3 tensor layout differs");
  const gauge = parameters.find(parameter => parameter.name === "scorer.2.bias");
  const payloadHash = await sha256(payload);
  // The pinned kernel's public loader only accepts a fresh-source envelope
  // or a full training checkpoint. This synthetic, in-memory adapter supplies
  // its format fields using the pinned code contract and sparse trained bits.
  // The placeholder runtime pins are not claims about the training producer.
  const placeholder = { path: "/model/browser-adapter", bytes: 1, sha256: "0".repeat(64) };
  const manifest = {
    schema: "mtg-kernel-fresh-initialization/v1",
    lineage_id: player ? "basilisk-4-browser-inference-adapter" : "basilisk-3-browser-inference-adapter",
    initializer: {
      identity: "trainer-seeded-v1", authority: "Python KernelPolicyValueNet.reset_seeded_parameters",
      base_seed: 0, model_init_seed: 6443515232517447393n, seed_derivation: "kernel-python-rl-trainer-sha256-v2",
    },
    producer: {
      source_git_commit: kernel, source_git_clean: false, source_files: sourceFiles,
      runtime: {
        python_version: "browser adapter", python_implementation: "browser adapter",
        platform_system: "Windows", platform_machine: "wasm32", byte_order: "little",
        torch_version: "browser adapter", device: "cpu", dtype: "torch.float32",
        deterministic_algorithms: true, num_threads: 1, num_interop_threads: 1,
        python_executable: placeholder, torch_C: placeholder, torch_cpu_library: placeholder,
      },
    },
    target: {
      registry: { path: "/model/runtime-registry", sha256: sourceFiles[7].sha256 },
      // The checked-in Pauper card definitions have evolved since the pinned spectator.
      card_db_hash: player ? "0777a48028de38d7" : "064a7c989255ab3c", registry_card_count: embeddingRows - 1,
      card_token_rule: "card-token=id+1; padding=0",
      feature_contract_digest: "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b", feature_encoding_digest: "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de",
      features_source_sha256: sourceFiles[5].sha256, feature_descriptor_sha256: sourceFiles[6].sha256,
    },
    model: {
      architecture: modelConfig.model_architecture_version,
      generator_model_config: modelConfig,
      generator_model_config_sha256: await sha256(encoder.encode(sortedJSON(modelConfig))),
    },
    payload: {
      file: "parameters.f32le", encoding: "ieee-754-binary32-little-endian",
      layout: "torch-named-parameters-c-contiguous-row-major-linear-output-input-no-padding-v1",
      bytes: payload.byteLength, element_count: payload.byteLength / 4, tensor_count: parameters.length,
      sha256: payloadHash,
      model_parameter_sha256: await sha256(concat(named)),
      parameter_layout_sha256: await sha256(encoder.encode(sortedJSON(parameters.map(({ sha256: _, ...layout }) => layout)))),
    },
    parameters,
    optimizer_bootstrap: {
      optimizer_identity: "native-adam-canonical-scorer-bias-gauge-v1", adam_step: 0,
      moment_initialization: "positive-zero-f32", value_head_gauge: "none",
      scorer_bias_anchor_bits: new DataView(payload.buffer).getUint32(gauge.byte_offset, true),
    },
  };
  const envelope = encoder.encode(sortedJSON(manifest) + "\n");
  const descriptor = encoder.encode(JSON.stringify({
    schema: "mtg-kernel-fresh-initialization-source/v1",
    initialization: { path: "/model/loader-envelope.json", sha256: await sha256(envelope) },
    parameters: { path: "/model/parameters.f32le", sha256: payloadHash },
  }));
  return {
    files: new Map([
      ["loader-envelope.json", envelope], ["parameters.f32le", payload], ["lean-import.json", descriptor],
    ]),
    source: {
      play_import: { path: "/model/lean-import.json", sha256: await sha256(descriptor) },
      feature_transfer: {
        expected_feature_contract_digest: featureContract,
        expected_feature_encoding_digest: featureEncoding,
      },
    },
  };
}

const errno = { success: 0, badFd: 8, invalid: 28, noEntry: 44, permission: 63 };
const preopen = 3;
const dir = encoder.encode("/model");
const fileType = { character: 2, directory: 3, regular: 4 };
const rights = {
  read: 1n << 1n, tell: 1n << 5n, pathOpen: 1n << 13n, pathStat: 1n << 18n,
  fdStat: 1n << 21n, seek: 1n << 2n,
};

function wasi(files) {
  let memory;
  let diagnostics = "";
  const descriptors = new Map();
  let nextFd = preopen + 1;
  const view = () => new DataView(memory.buffer);
  const bytes = (ptr, len) => new Uint8Array(memory.buffer, ptr, len);
  const writeU32 = (ptr, value) => view().setUint32(ptr, value, true);
  const writeU64 = (ptr, value) => view().setBigUint64(ptr, value, true);
  const pathFile = (ptr, len) => {
    const name = decoder.decode(bytes(ptr, len));
    return files.get(name.startsWith("/model/") ? name.slice(dir.length + 1) : name);
  };
  function fstat(ptr, type, size) {
    bytes(ptr, 64).fill(0);
    view().setUint8(ptr + 16, type);
    writeU64(ptr + 24, 1n);
    writeU64(ptr + 32, BigInt(size));
    return errno.success;
  }
  function emptyVector(count, size) {
    writeU32(count, 0);
    writeU32(size, 0);
    return errno.success;
  }
  const fileRights = rights.read | rights.fdStat | rights.seek | rights.tell;
  return {
    attach(wasmMemory) { memory = wasmMemory; },
    diagnostics() { return diagnostics; },
    imports: {
      args_sizes_get: emptyVector,
      environ_sizes_get: emptyVector,
      args_get: () => errno.success,
      environ_get: () => errno.success,
      random_get(ptr, len) {
        for (let offset = 0; offset < len; offset += 65536) {
          crypto.getRandomValues(bytes(ptr + offset, Math.min(65536, len - offset)));
        }
        return errno.success;
      },
      clock_time_get(clock, _precision, ptr) {
        if (clock !== 0 && clock !== 1) return errno.invalid;
        const nanos = clock === 0
          ? BigInt(Date.now()) * 1_000_000n
          : BigInt(Math.floor(performance.now() * 1e6));
        writeU64(ptr, nanos);
        return errno.success;
      },
      fd_prestat_get(fd, ptr) {
        if (fd !== preopen) return errno.badFd;
        bytes(ptr, 8).fill(0);
        writeU32(ptr + 4, dir.length);
        return errno.success;
      },
      fd_prestat_dir_name(fd, ptr, len) {
        if (fd !== preopen) return errno.badFd;
        if (len < dir.length) return errno.invalid;
        bytes(ptr, dir.length).set(dir);
        return errno.success;
      },
      fd_fdstat_get(fd, ptr) {
        let type, base, inheriting = 0n;
        if (fd === preopen) {
          type = fileType.directory;
          base = rights.pathOpen | rights.pathStat | rights.fdStat;
          inheriting = fileRights;
        } else if (descriptors.has(fd)) {
          type = fileType.regular;
          base = fileRights;
        } else if (fd >= 0 && fd <= 2) {
          type = fileType.character;
          base = fd === 0 ? rights.read : 1n << 6n;
        } else {
          return errno.badFd;
        }
        bytes(ptr, 24).fill(0);
        view().setUint8(ptr, type);
        writeU64(ptr + 8, base);
        writeU64(ptr + 16, inheriting);
        return errno.success;
      },
      fd_filestat_get(fd, ptr) {
        if (fd === preopen) return fstat(ptr, fileType.directory, 0);
        const entry = descriptors.get(fd);
        return entry ? fstat(ptr, fileType.regular, entry.data.byteLength) : errno.badFd;
      },
      path_filestat_get(fd, _flags, path, len, ptr) {
        if (fd !== preopen) return errno.badFd;
        const data = pathFile(path, len);
        return data ? fstat(ptr, fileType.regular, data.byteLength) : errno.noEntry;
      },
      path_open(fd, _flags, path, len, oflags, base, _inheriting, fdflags, opened) {
        if (fd !== preopen) return errno.badFd;
        if (oflags !== 0 || fdflags !== 0 || (base & (1n << 6n))) return errno.permission;
        const data = pathFile(path, len);
        if (!data) return errno.noEntry;
        const handle = nextFd++;
        descriptors.set(handle, { data, offset: 0 });
        writeU32(opened, handle);
        return errno.success;
      },
      fd_close(fd) {
        return descriptors.delete(fd) ? errno.success : errno.badFd;
      },
      fd_read(fd, iov, count, read) {
        const entry = descriptors.get(fd);
        if (!entry) return errno.badFd;
        let total = 0;
        for (let i = 0; i < count; i++) {
          const p = view().getUint32(iov + 8 * i, true);
          const size = view().getUint32(iov + 8 * i + 4, true);
          const chunk = entry.data.subarray(entry.offset, entry.offset + size);
          bytes(p, chunk.byteLength).set(chunk);
          entry.offset += chunk.byteLength;
          total += chunk.byteLength;
          if (chunk.byteLength < size) break;
        }
        writeU32(read, total);
        return errno.success;
      },
      fd_seek(fd, offset, whence, cursor) {
        const entry = descriptors.get(fd);
        if (!entry) return errno.badFd;
        const anchor = [0, entry.offset, entry.data.byteLength][whence];
        const position = anchor + Number(offset);
        if (!Number.isSafeInteger(position) || position < 0) return errno.invalid;
        entry.offset = position;
        writeU64(cursor, BigInt(position));
        return errno.success;
      },
      fd_sync: () => errno.permission,
      fd_write(fd, iov, count, written) {
        if (fd !== 1 && fd !== 2) return errno.badFd;
        let total = 0;
        for (let i = 0; i < count; i++) {
          const p = view().getUint32(iov + 8 * i, true);
          const size = view().getUint32(iov + 8 * i + 4, true);
          diagnostics = (diagnostics + new TextDecoder().decode(bytes(p, size))).slice(-4096);
          total += size;
        }
        writeU32(written, total);
        return errno.success;
      },
      proc_exit(code) { throw new WebAssembly.RuntimeError("WASM exited " + code); },
    },
  };
}

export async function decompress(bytes) {
  const data = new Uint8Array(bytes);
  if (data[0] !== 0x1f || data[1] !== 0x8b) return data;
  try {
    const stream = new Blob([data]).stream().pipeThrough(new DecompressionStream("gzip"));
    return new Uint8Array(await new Response(stream).arrayBuffer());
  } catch (cause) {
    throw new Error("Could not decompress gzip asset. The download may be incomplete or corrupt.", { cause });
  }
}

export async function compileEngine(bytes) {
  const wasm = await decompress(bytes);
  if (wasm.byteLength !== MODULE_BYTES) {
    throw new Error("Basilisk 3 WASM byte count differs from the pinned module.");
  }
  if (await sha256(wasm) !== MODULE_SHA256) {
    throw new Error("Basilisk 3 WASM SHA-256 differs from the pinned module.");
  }
  return WebAssembly.compile(wasm);
}

export async function instantiateEngine(module, files) {
  const runtime = wasi(files);
  const instance = await WebAssembly.instantiate(module, { wasi_snapshot_preview1: runtime.imports });
  const { memory, engine_alloc: alloc, engine_free: free, engine_call: call, _initialize: initialize } = instance.exports;
  runtime.attach(memory);
  initialize?.();
  function callText(request) {
    const input = encoder.encode(JSON.stringify(request));
    const ptr = alloc(input.byteLength) >>> 0;
    let trapped = false;
    try {
      new Uint8Array(memory.buffer, ptr, input.byteLength).set(input);
      const packed = call(ptr, input.byteLength);
      const result = Number(packed & 0xffffffffn);
      const length = Number((packed >> 32n) & 0xffffffffn);
      try {
        return decoder.decode(new Uint8Array(memory.buffer, result, length));
      } finally {
        free(result, length);
      }
    } catch (error) {
      trapped = error instanceof WebAssembly.RuntimeError;
      if (trapped && runtime.diagnostics()) {
        throw new WebAssembly.RuntimeError(error.message + ": " + runtime.diagnostics(), { cause: error });
      }
      throw error;
    } finally {
      if (!trapped) free(ptr, input.byteLength);
    }
  }
  function request(message) {
    const result = JSON.parse(callText(message));
    if ("error" in result) throw new Error(result.error);
    return result.ok;
  }
  return { callText, request, memoryBytes: () => memory.buffer.byteLength };
}

export function createEngine(module, weights) {
  return loadPolicy(module, weights, false);
}

export function createPlayEngine(module, weights) {
  return loadPolicy(module, weights, true);
}

async function loadPolicy(module, weights, player) {
  const { files, source } = await leanFiles(new Uint8Array(weights), player);
  const engine = await instantiateEngine(module, files);
  engine.request({ op: "load", source });
  files.clear();
  return engine;
}

async function fetchBytes(url) {
  const response = await fetch(url);
  if (!response.ok) throw new Error("Could not load " + url + " (HTTP " + response.status + ")");
  return response.arrayBuffer();
}

export async function loadEngine(wasmUrl, botUrl) {
  const [wasm, bot] = await Promise.all([fetchBytes(wasmUrl), fetchBytes(botUrl)]);
  return createEngine(await compileEngine(wasm), await decompress(bot));
}

export function playGame(engine, { seed, decks, startingSeat }) {
  const start = performance.now();
  engine.request({ op: "new_game", seed, decks, starting_seat: startingSeat });
  const trace = engine.request({ op: "play_out" });
  return { trace, compute_ms: performance.now() - start, wasm_memory_bytes: engine.memoryBytes() };
}
