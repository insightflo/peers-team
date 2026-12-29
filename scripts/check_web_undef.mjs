#!/usr/bin/env node
/**
 * Zero-dependency undeclared-identifier checker for browser <script> blocks
 * (default: web/team.html).
 *
 * Uses a standalone ES2022 tokenizer + recursive-descent scope analyzer to
 * catch references to variables or functions that are not declared in any
 * enclosing lexical/function/global scope (for example, helper functions
 * referenced outside the closure where they are defined).
 *
 * Usage:
 *   node scripts/check_web_undef.mjs [file.html | file.js | -]
 *   node scripts/check_web_undef.mjs --json web/team.html
 *   node scripts/check_web_undef.mjs --allow foo,bar web/team.html
 */

import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';

const BUILTIN_GLOBALS = new Set([
  // ECMAScript language globals
  'globalThis', 'Infinity', 'NaN', 'undefined', 'arguments',
  'Object', 'Function', 'Boolean', 'Symbol', 'Error', 'AggregateError',
  'EvalError', 'RangeError', 'ReferenceError', 'SyntaxError', 'TypeError',
  'URIError', 'Number', 'BigInt', 'Math', 'Date', 'String', 'RegExp',
  'Array', 'Int8Array', 'Uint8Array', 'Uint8ClampedArray', 'Int16Array',
  'Uint16Array', 'Int32Array', 'Uint32Array', 'Float16Array', 'Float32Array',
  'Float64Array', 'BigInt64Array', 'BigUint64Array', 'Map', 'Set',
  'WeakMap', 'WeakSet', 'WeakRef', 'FinalizationRegistry', 'ArrayBuffer',
  'SharedArrayBuffer', 'Atomics', 'DataView', 'JSON', 'Promise', 'Proxy',
  'Reflect', 'Intl', 'Iterator',
  'eval', 'isFinite', 'isNaN', 'parseFloat', 'parseInt',
  'decodeURI', 'decodeURIComponent', 'encodeURI', 'encodeURIComponent',
  'escape', 'unescape',

  // Window / DOM / Browser Web APIs
  'window', 'self', 'document', 'location', 'history', 'navigator',
  'screen', 'frames', 'parent', 'top', 'opener', 'name', 'status',
  'devicePixelRatio', 'innerWidth', 'innerHeight', 'outerWidth', 'outerHeight',
  'scrollX', 'scrollY', 'pageXOffset', 'pageYOffset', 'visualViewport',
  'console', 'performance', 'crypto', 'caches', 'indexedDB',
  'localStorage', 'sessionStorage', 'cookieStore',
  'fetch', 'Headers', 'Request', 'Response', 'AbortController', 'AbortSignal',
  'URL', 'URLSearchParams', 'URLPattern',
  'FormData', 'Blob', 'File', 'FileList', 'FileReader', 'DataTransfer',
  'Event', 'CustomEvent', 'MouseEvent', 'PointerEvent', 'KeyboardEvent',
  'InputEvent', 'FocusEvent', 'TouchEvent', 'WheelEvent', 'DragEvent',
  'ClipboardEvent', 'SubmitEvent', 'HashChangeEvent', 'PopStateEvent',
  'MessageEvent', 'ErrorEvent', 'PromiseRejectionEvent', 'EventTarget',
  'Node', 'NodeList', 'HTMLCollection', 'Element', 'HTMLElement',
  'SVGElement', 'Document', 'DocumentFragment', 'ShadowRoot',
  'Text', 'Comment', 'Attr', 'Range', 'Selection', 'DOMParser',
  'XMLSerializer', 'XMLHttpRequest', 'EventSource', 'WebSocket',
  'Worker', 'SharedWorker', 'ServiceWorker', 'BroadcastChannel',
  'MessageChannel', 'MessagePort',
  'CSS', 'CSSStyleSheet', 'MediaQueryList', 'getComputedStyle', 'matchMedia',
  'MutationObserver', 'IntersectionObserver', 'ResizeObserver',
  'PerformanceObserver', 'ReportingObserver',
  'DOMRect', 'DOMRectReadOnly', 'DOMMatrix', 'DOMPoint',
  'Image', 'Audio', 'Option', 'CanvasRenderingContext2D', 'OffscreenCanvas',
  'HTMLInputElement', 'HTMLTextAreaElement', 'HTMLSelectElement',
  'HTMLButtonElement', 'HTMLFormElement', 'HTMLAnchorElement',
  'HTMLImageElement', 'HTMLCanvasElement', 'HTMLDialogElement',
  'HTMLTemplateElement',
  'TextEncoder', 'TextDecoder', 'ReadableStream', 'WritableStream',
  'TransformStream', 'CompressionStream', 'DecompressionStream',
  'structuredClone', 'queueMicrotask', 'reportError',
  'atob', 'btoa', 'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval',
  'requestAnimationFrame', 'cancelAnimationFrame',
  'requestIdleCallback', 'cancelIdleCallback',
  'alert', 'confirm', 'prompt', 'print', 'open', 'close', 'focus', 'blur',
  'scroll', 'scrollTo', 'scrollBy', 'postMessage', 'getSelection',
  'createImageBitmap', 'showOpenFilePicker', 'showSaveFilePicker',
  'ClipboardItem', 'Notification', 'Permissions', 'Geolocation',
  'WebAssembly', 'Buffer',
]);

const KEYWORDS = new Set([
  'async', 'await', 'break', 'case', 'catch', 'class', 'const', 'continue',
  'debugger', 'default', 'delete', 'do', 'else', 'enum', 'export', 'extends',
  'false', 'finally', 'for', 'function', 'get', 'if', 'import', 'in',
  'instanceof', 'let', 'new', 'null', 'of', 'return', 'set', 'static',
  'super', 'switch', 'this', 'throw', 'true', 'try', 'typeof', 'var', 'void',
  'while', 'with', 'yield',
]);

// Keywords after which `/` starts a regex literal rather than division.
const REGEX_PREV_KEYWORDS = new Set([
  'await', 'case', 'delete', 'do', 'else', 'export', 'extends', 'in',
  'instanceof', 'new', 'of', 'return', 'throw', 'typeof', 'void', 'yield',
]);

const REGEX_PREV_PUNCTS = new Set([
  '(', '[', '{', ',', ';', ':', '?', '=', '+=', '-=', '*=', '/=', '%=',
  '**=', '<<=', '>>=', '>>>=', '&=', '^=', '|=', '&&=', '||=', '??=',
  '==', '!=', '===', '!==', '<', '<=', '>', '>=', '+', '-', '*', '/', '%',
  '**', '<<', '>>', '>>>', '&', '|', '^', '!', '~', '&&', '||', '??', '=>',
  '...',
]);

const MULTI_PUNCTS = [
  '>>>=', '===', '!==', '>>>', '<<=', '>>=', '**=', '&&=', '||=', '??=', '...',
  '==', '!=', '<=', '>=', '<<', '>>', '&&', '||', '??', '?.', '=>', '**',
  '++', '--', '+=', '-=', '*=', '/=', '%=', '&=', '^=', '|=',
];

function isIdStart(ch) {
  return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || ch === '_' || ch === '$';
}

function isIdPart(ch) {
  return isIdStart(ch) || (ch >= '0' && ch <= '9');
}

function isDigit(ch) {
  return ch >= '0' && ch <= '9';
}

/**
 * Extract <script> blocks from HTML, or return the full file for JS input.
 */
function extractScripts(source, filename) {
  if (/\.m?js$/i.test(filename)) {
    return [{ code: source, lineOffset: 0, label: filename }];
  }
  const scripts = [];
  const re = /<script\b([^>]*)>([\s\S]*?)<\/script>/gi;
  let m;
  let idx = 0;
  while ((m = re.exec(source))) {
    const attrs = m[1] || '';
    // Skip JSON data blocks / external scripts without inline code
    if (/\bsrc\s*=/i.test(attrs)) continue;
    const typeMatch = /\btype\s*=\s*["']?([^"'\s>]+)/i.exec(attrs);
    if (typeMatch) {
      const t = typeMatch[1].toLowerCase();
      if (!t.includes('javascript') && t !== 'module') continue;
    }
    idx += 1;
    const openEnd = m.index + m[0].indexOf('>') + 1;
    const lineOffset = source.slice(0, openEnd).split('\n').length - 1;
    scripts.push({
      code: m[2],
      lineOffset,
      label: `${filename}#script${idx}`,
    });
  }
  if (scripts.length === 0 && !/<html|<script/i.test(source)) {
    return [{ code: source, lineOffset: 0, label: filename }];
  }
  return scripts;
}

/**
 * Tokenize ES2022 source into a flat array of tokens with line/col.
 * Template literals with expressions are split into:
 *   - template_no_sub: `abc`
 *   - template_head: `abc${
 *   - ... expression tokens ...
 *   - template_middle: }def${
 *   - ... expression tokens ...
 *   - template_tail: }ghi`
 */
function tokenize(src, lineOffset = 0) {
  const tokens = [];
  const len = src.length;
  let i = 0;
  let line = 1 + lineOffset;
  let col = 1;
  // Stack of brace depths for active template expressions
  const templateBraceStack = [];

  function advance(n = 1) {
    for (let k = 0; k < n; k++) {
      const ch = src[i++];
      if (ch === '\n') {
        line += 1;
        col = 1;
      } else {
        col += 1;
      }
    }
  }

  function prevSig() {
    return tokens.length > 0 ? tokens[tokens.length - 1] : null;
  }

  function canStartRegex() {
    const p = prevSig();
    if (!p) return true;
    if (p.type === 'punct') {
      if (p.value === ')' || p.value === ']' || p.value === '}' || p.value === '++' || p.value === '--') {
        return false;
      }
      return REGEX_PREV_PUNCTS.has(p.value);
    }
    if (p.type === 'id') return REGEX_PREV_KEYWORDS.has(p.value);
    if (p.type === 'template_head' || p.type === 'template_middle') return true;
    return false;
  }

  function readTemplateChunk(startType, startLine, startCol) {
    let value = '';
    while (i < len) {
      const ch = src[i];
      if (ch === '\\') {
        value += ch;
        advance();
        if (i < len) {
          value += src[i];
          advance();
        }
        continue;
      }
      if (ch === '`') {
        advance();
        tokens.push({
          type: startType === 'head' ? 'template_no_sub' : 'template_tail',
          value,
          line: startLine,
          col: startCol,
        });
        return;
      }
      if (ch === '$' && src[i + 1] === '{') {
        advance(2);
        templateBraceStack.push(0);
        tokens.push({
          type: startType === 'head' ? 'template_head' : 'template_middle',
          value,
          line: startLine,
          col: startCol,
        });
        return;
      }
      value += ch;
      advance();
    }
    throw new SyntaxError(`Unterminated template literal at ${startLine}:${startCol}`);
  }

  let sawNewline = false;

  while (i < len) {
    const ch = src[i];

    // Whitespace
    if (ch === ' ' || ch === '\t' || ch === '\r' || ch === '\f' || ch === '\v' || ch === '\u00a0') {
      advance();
      continue;
    }
    if (ch === '\n') {
      sawNewline = true;
      advance();
      continue;
    }

    // Comments
    if (ch === '/' && src[i + 1] === '/') {
      advance(2);
      while (i < len && src[i] !== '\n') advance();
      continue;
    }
    if (ch === '/' && src[i + 1] === '*') {
      advance(2);
      while (i < len && !(src[i] === '*' && src[i + 1] === '/')) {
        if (src[i] === '\n') sawNewline = true;
        advance();
      }
      if (i < len) advance(2);
      continue;
    }

    const startLine = line;
    const startCol = col;
    const nlBefore = sawNewline;
    sawNewline = false;

    // Template literal start
    if (ch === '`') {
      advance();
      readTemplateChunk('head', startLine, startCol);
      if (tokens.length) tokens[tokens.length - 1].nlBefore = nlBefore;
      continue;
    }

    // Closing brace: may resume a template literal
    if (ch === '}' && templateBraceStack.length > 0) {
      const depth = templateBraceStack[templateBraceStack.length - 1];
      if (depth === 0) {
        templateBraceStack.pop();
        advance();
        readTemplateChunk('middle', startLine, startCol);
        if (tokens.length) tokens[tokens.length - 1].nlBefore = nlBefore;
        continue;
      }
      templateBraceStack[templateBraceStack.length - 1] = depth - 1;
      advance();
      tokens.push({ type: 'punct', value: '}', line: startLine, col: startCol, nlBefore });
      continue;
    }

    if (ch === '{' && templateBraceStack.length > 0) {
      templateBraceStack[templateBraceStack.length - 1] += 1;
      advance();
      tokens.push({ type: 'punct', value: '{', line: startLine, col: startCol, nlBefore });
      continue;
    }

    // Strings
    if (ch === '"' || ch === "'") {
      const quote = ch;
      advance();
      let value = '';
      while (i < len && src[i] !== quote) {
        if (src[i] === '\\') {
          value += src[i];
          advance();
          if (i < len) {
            value += src[i];
            advance();
          }
          continue;
        }
        value += src[i];
        advance();
      }
      if (i < len) advance();
      tokens.push({ type: 'string', value, line: startLine, col: startCol, nlBefore });
      continue;
    }

    // Regex literal
    if (ch === '/' && canStartRegex()) {
      advance();
      let inClass = false;
      let value = '/';
      while (i < len) {
        const rc = src[i];
        if (rc === '\\') {
          value += rc;
          advance();
          if (i < len) {
            value += src[i];
            advance();
          }
          continue;
        }
        if (rc === '[') {
          inClass = true;
          value += rc;
          advance();
          continue;
        }
        if (rc === ']') {
          inClass = false;
          value += rc;
          advance();
          continue;
        }
        if (rc === '/' && !inClass) {
          value += rc;
          advance();
          break;
        }
        if (rc === '\n') break;
        value += rc;
        advance();
      }
      while (i < len && /[a-z]/i.test(src[i])) {
        value += src[i];
        advance();
      }
      tokens.push({ type: 'regex', value, line: startLine, col: startCol, nlBefore });
      continue;
    }

    // Numbers
    if (isDigit(ch) || (ch === '.' && isDigit(src[i + 1] || ''))) {
      let value = '';
      while (i < len && /[0-9a-fA-FxXoObBeE._n]/.test(src[i])) {
        if ((src[i] === 'e' || src[i] === 'E') && (src[i + 1] === '+' || src[i + 1] === '-')) {
          value += src[i];
          advance();
        }
        value += src[i];
        advance();
      }
      tokens.push({ type: 'number', value, line: startLine, col: startCol, nlBefore });
      continue;
    }

    // Identifiers / keywords
    if (isIdStart(ch)) {
      let value = '';
      while (i < len && isIdPart(src[i])) {
        value += src[i];
        advance();
      }
      tokens.push({ type: 'id', value, line: startLine, col: startCol, nlBefore });
      continue;
    }

    // Multi-char punctuation
    let matched = '';
    for (const mp of MULTI_PUNCTS) {
      if (src.startsWith(mp, i)) {
        matched = mp;
        break;
      }
    }
    if (matched) {
      // Avoid confusing `?.5` ternary followed by decimal with optional chaining
      if (matched === '?.' && isDigit(src[i + 2] || '')) {
        matched = '?';
      }
      advance(matched.length);
      tokens.push({ type: 'punct', value: matched, line: startLine, col: startCol, nlBefore });
      continue;
    }

    // Single-char punctuation
    advance();
    tokens.push({ type: 'punct', value: ch, line: startLine, col: startCol, nlBefore });
  }

  return tokens;
}

class Scope {
  constructor(kind, parent, name = '<top>') {
    this.kind = kind; // 'global' | 'function' | 'block' | 'catch' | 'class'
    this.parent = parent;
    this.name = name;
    this.bindings = new Set();
    this.children = [];
    if (parent) parent.children.push(this);
  }

  declare(id) {
    if (id) this.bindings.add(id);
  }

  functionScope() {
    let s = this;
    while (s && s.kind !== 'function' && s.kind !== 'global') {
      s = s.parent;
    }
    return s || this;
  }

  enclosingFunctionName() {
    let s = this;
    while (s) {
      if (s.kind === 'function' || s.kind === 'global') return s.name;
      s = s.parent;
    }
    return '<top>';
  }

  has(id) {
    let s = this;
    while (s) {
      if (s.bindings.has(id)) return true;
      s = s.parent;
    }
    return false;
  }
}

/**
 * Recursive-descent parser focused on exact lexical/function scope binding and
 * identifier reference collection (hoisting-aware).
 */
class Analyzer {
  constructor(tokens, label, allowSet) {
    this.tokens = tokens;
    this.pos = 0;
    this.label = label;
    this.allowSet = allowSet;
    this.globalScope = new Scope('global', null, '<top>');
    this.scope = this.globalScope;
    // References recorded as { name, line, col, scope }
    this.refs = [];
    this.labels = new Set();
  }

  peek(offset = 0) {
    return this.tokens[this.pos + offset] || null;
  }

  eof() {
    return this.pos >= this.tokens.length;
  }

  next() {
    return this.tokens[this.pos++] || null;
  }

  isPunct(value, offset = 0) {
    const t = this.peek(offset);
    return !!t && t.type === 'punct' && t.value === value;
  }

  isId(value, offset = 0) {
    const t = this.peek(offset);
    if (!t || t.type !== 'id') return false;
    return value === undefined ? true : t.value === value;
  }

  eatPunct(value) {
    if (this.isPunct(value)) {
      return this.next();
    }
    return null;
  }

  eatId(value) {
    if (this.isId(value)) {
      return this.next();
    }
    return null;
  }

  recordRef(tok) {
    if (!tok || tok.type !== 'id') return;
    if (KEYWORDS.has(tok.value)) return;
    this.refs.push({
      name: tok.value,
      line: tok.line,
      col: tok.col,
      scope: this.scope,
    });
  }

  pushScope(kind, name) {
    this.scope = new Scope(kind, this.scope, name || this.scope.enclosingFunctionName());
    return this.scope;
  }

  popScope() {
    if (this.scope.parent) this.scope = this.scope.parent;
  }

  analyze() {
    while (!this.eof()) {
      this.parseStatement();
    }
    const undef = [];
    for (const ref of this.refs) {
      if (ref.scope.has(ref.name)) continue;
      if (BUILTIN_GLOBALS.has(ref.name)) continue;
      if (this.allowSet.has(ref.name)) continue;
      undef.push({
        label: this.label,
        name: ref.name,
        line: ref.line,
        col: ref.col,
        inFunction: ref.scope.enclosingFunctionName(),
      });
    }
    return undef;
  }

  // Find matching closing delimiter index for '(', '[', or '{' starting at startIdx.
  findMatching(startIdx, openCh, closeCh) {
    let depth = 0;
    for (let k = startIdx; k < this.tokens.length; k++) {
      const t = this.tokens[k];
      if (t.type === 'punct') {
        if (t.value === openCh) depth += 1;
        else if (t.value === closeCh) {
          depth -= 1;
          if (depth === 0) return k;
        }
      }
    }
    return -1;
  }

  isArrowAtCurrent() {
    const t = this.peek();
    if (!t) return false;
    // async (...) => ...  or  async x => ...
    if (t.type === 'id' && t.value === 'async') {
      const t1 = this.peek(1);
      if (!t1 || t1.nlBefore) return false;
      if (t1.type === 'id' && this.isPunct('=>', 2) && !this.peek(2)?.nlBefore) {
        return true;
      }
      if (t1.type === 'punct' && t1.value === '(') {
        const closeIdx = this.findMatching(this.pos + 1, '(', ')');
        if (closeIdx >= 0) {
          const after = this.tokens[closeIdx + 1];
          return !!after && !after.nlBefore && after.type === 'punct' && after.value === '=>';
        }
      }
      return false;
    }
    // x => ...
    if (t.type === 'id' && this.isPunct('=>', 1) && !this.peek(1)?.nlBefore) {
      return true;
    }
    // (...) => ...
    if (t.type === 'punct' && t.value === '(') {
      const closeIdx = this.findMatching(this.pos, '(', ')');
      if (closeIdx >= 0) {
        const after = this.tokens[closeIdx + 1];
        return !!after && !after.nlBefore && after.type === 'punct' && after.value === '=>';
      }
    }
    return false;
  }

  parseArrowFunction() {
    this.eatId('async');
    const prevName = this.scope.enclosingFunctionName();
    this.pushScope('function', `${prevName}.<arrow>`);
    if (this.eatPunct('(')) {
      this.parseParamList();
      this.eatPunct(')');
    } else if (this.isId()) {
      const p = this.next();
      this.scope.declare(p.value);
    }
    this.eatPunct('=>');
    if (this.isPunct('{')) {
      this.parseBlock(false);
    } else {
      this.parseAssignmentExpr();
    }
    this.popScope();
  }

  parseFunction(isDeclaration, inferredName = '') {
    this.eatId('async');
    this.eatPunct('*');
    const fnToken = this.eatId('function');
    if (!fnToken) return;
    if (this.eatPunct('*')) {
      // generator
    }
    let fnName = '';
    if (this.isId() && !KEYWORDS.has(this.peek().value)) {
      fnName = this.next().value;
      if (isDeclaration) {
        // Hoist function declaration to enclosing function/global scope
        this.scope.functionScope().declare(fnName);
      }
    }
    const displayName = fnName || inferredName || `${this.scope.enclosingFunctionName()}.<fn>`;
    this.pushScope('function', displayName);
    if (!isDeclaration && fnName) {
      this.scope.declare(fnName);
    }
    if (this.eatPunct('(')) {
      this.parseParamList();
      this.eatPunct(')');
    }
    if (this.isPunct('{')) {
      this.parseBlock(false);
    }
    this.popScope();
  }

  parseParamList() {
    while (!this.eof() && !this.isPunct(')')) {
      this.eatPunct('...');
      this.parseBindingPattern('param');
      if (this.eatPunct('=')) {
        this.parseAssignmentExpr();
      }
      if (!this.eatPunct(',')) break;
    }
  }

  parseBindingPattern(kind) {
    // kind: 'var' | 'let' | 'const' | 'param' | 'catch'
    const targetScope = kind === 'var' ? this.scope.functionScope() : this.scope;

    if (this.isId()) {
      const t = this.next();
      if (!KEYWORDS.has(t.value)) {
        targetScope.declare(t.value);
      }
      return t.value;
    }

    if (this.eatPunct('{')) {
      while (!this.eof() && !this.isPunct('}')) {
        if (this.eatPunct('...')) {
          this.parseBindingPattern(kind);
          if (!this.eatPunct(',')) break;
          continue;
        }
        if (this.eatPunct('[')) {
          // Computed property key: { [expr]: target }
          this.parseExpr();
          this.eatPunct(']');
          if (this.eatPunct(':')) {
            this.parseBindingPattern(kind);
            if (this.eatPunct('=')) this.parseAssignmentExpr();
          }
        } else {
          const keyTok = this.next();
          if (this.eatPunct(':')) {
            this.parseBindingPattern(kind);
            if (this.eatPunct('=')) this.parseAssignmentExpr();
          } else if (keyTok && keyTok.type === 'id' && !KEYWORDS.has(keyTok.value)) {
            targetScope.declare(keyTok.value);
            if (this.eatPunct('=')) this.parseAssignmentExpr();
          }
        }
        if (!this.eatPunct(',')) break;
      }
      this.eatPunct('}');
      return '';
    }

    if (this.eatPunct('[')) {
      while (!this.eof() && !this.isPunct(']')) {
        if (this.eatPunct(',')) continue;
        this.eatPunct('...');
        this.parseBindingPattern(kind);
        if (this.eatPunct('=')) {
          this.parseAssignmentExpr();
        }
        if (!this.eatPunct(',')) break;
      }
      this.eatPunct(']');
      return '';
    }

    return '';
  }

  parseVarDecl(kind, inForHeader = false) {
    // consumes var / let / const
    this.next();
    while (!this.eof()) {
      const boundName = this.parseBindingPattern(kind);
      if (this.eatPunct('=')) {
        this.parseAssignmentExpr(inForHeader, boundName);
      }
      if (!this.eatPunct(',')) break;
    }
  }

  parseClass(isDeclaration) {
    this.eatId('class');
    let className = '';
    if (this.isId() && !KEYWORDS.has(this.peek().value)) {
      className = this.next().value;
      if (isDeclaration) {
        this.scope.declare(className);
      }
    }
    this.pushScope('class', className || '<class>');
    if (!isDeclaration && className) this.scope.declare(className);
    if (this.eatId('extends')) {
      this.parseLeftHandSideExpr();
    }
    if (this.eatPunct('{')) {
      while (!this.eof() && !this.isPunct('}')) {
        if (this.eatPunct(';')) continue;
        this.eatId('static');
        this.eatId('async');
        this.eatId('get');
        this.eatId('set');
        this.eatPunct('*');
        if (this.eatPunct('[')) {
          this.parseExpr();
          this.eatPunct(']');
        } else if (this.peek()?.type === 'id' || this.peek()?.type === 'string' || this.peek()?.type === 'number') {
          this.next();
        }
        if (this.eatPunct('(')) {
          this.pushScope('function', `${className || '<class>'}.method`);
          this.parseParamList();
          this.eatPunct(')');
          if (this.isPunct('{')) this.parseBlock(false);
          this.popScope();
        } else if (this.eatPunct('=')) {
          this.parseAssignmentExpr();
        }
      }
      this.eatPunct('}');
    }
    this.popScope();
  }

  parseBlock(createScope = true) {
    if (!this.eatPunct('{')) return;
    if (createScope) this.pushScope('block');
    while (!this.eof() && !this.isPunct('}')) {
      this.parseStatement();
    }
    this.eatPunct('}');
    if (createScope) this.popScope();
  }

  parseStatement() {
    if (this.eof()) return;
    const t = this.peek();

    if (this.eatPunct(';')) return;
    if (this.isPunct('{')) {
      this.parseBlock(true);
      return;
    }

    if (t.type === 'id') {
      // Labeled statement: label: stmt
      if (!KEYWORDS.has(t.value) && this.isPunct(':', 1)) {
        const lbl = this.next();
        this.next(); // ':'
        this.labels.add(lbl.value);
        this.parseStatement();
        return;
      }

      if (t.value === 'function' || (t.value === 'async' && this.isId('function', 1) && !this.peek(1)?.nlBefore)) {
        this.parseFunction(true);
        return;
      }

      if (t.value === 'class') {
        this.parseClass(true);
        return;
      }

      if (t.value === 'var' || t.value === 'let' || t.value === 'const') {
        // Distinguish `let` used as identifier in non-strict mode edge cases
        const nextTok = this.peek(1);
        if (t.value !== 'let' || (nextTok && (nextTok.type === 'id' || (nextTok.type === 'punct' && (nextTok.value === '{' || nextTok.value === '['))))) {
          this.parseVarDecl(t.value);
          this.eatPunct(';');
          return;
        }
      }

      if (t.value === 'if') {
        this.next();
        if (this.eatPunct('(')) {
          this.parseExpr();
          this.eatPunct(')');
        }
        this.parseStatement();
        if (this.eatId('else')) {
          this.parseStatement();
        }
        return;
      }

      if (t.value === 'while') {
        this.next();
        if (this.eatPunct('(')) {
          this.parseExpr();
          this.eatPunct(')');
        }
        this.parseStatement();
        return;
      }

      if (t.value === 'do') {
        this.next();
        this.parseStatement();
        if (this.eatId('while') && this.eatPunct('(')) {
          this.parseExpr();
          this.eatPunct(')');
        }
        this.eatPunct(';');
        return;
      }

      if (t.value === 'for') {
        this.next();
        this.eatId('await');
        this.pushScope('block');
        if (this.eatPunct('(')) {
          const head = this.peek();
          if (head && head.type === 'id' && (head.value === 'var' || head.value === 'let' || head.value === 'const')) {
            this.parseVarDecl(head.value, true);
          } else if (!this.isPunct(';')) {
            this.parseExpr(true);
          }
          if (this.eatId('in') || this.eatId('of')) {
            this.parseExpr();
          } else if (this.eatPunct(';')) {
            if (!this.isPunct(';')) this.parseExpr();
            this.eatPunct(';');
            if (!this.isPunct(')')) this.parseExpr();
          }
          this.eatPunct(')');
        }
        this.parseStatement();
        this.popScope();
        return;
      }

      if (t.value === 'switch') {
        this.next();
        if (this.eatPunct('(')) {
          this.parseExpr();
          this.eatPunct(')');
        }
        this.pushScope('block');
        if (this.eatPunct('{')) {
          while (!this.eof() && !this.isPunct('}')) {
            if (this.eatId('case')) {
              this.parseExpr();
              this.eatPunct(':');
            } else if (this.eatId('default')) {
              this.eatPunct(':');
            } else {
              this.parseStatement();
            }
          }
          this.eatPunct('}');
        }
        this.popScope();
        return;
      }

      if (t.value === 'try') {
        this.next();
        this.parseBlock(true);
        if (this.eatId('catch')) {
          this.pushScope('catch');
          if (this.eatPunct('(')) {
            this.parseBindingPattern('catch');
            this.eatPunct(')');
          }
          this.parseBlock(false);
          this.popScope();
        }
        if (this.eatId('finally')) {
          this.parseBlock(true);
        }
        return;
      }

      if (t.value === 'return' || t.value === 'throw') {
        this.next();
        if (!this.eof() && !this.isPunct(';') && !this.isPunct('}') && !this.peek()?.nlBefore) {
          this.parseExpr();
        }
        this.eatPunct(';');
        return;
      }

      if (t.value === 'break' || t.value === 'continue') {
        this.next();
        // Skip optional label identifier without recording as variable ref
        if (this.isId() && !this.peek()?.nlBefore && !KEYWORDS.has(this.peek().value)) {
          this.next();
        }
        this.eatPunct(';');
        return;
      }

      if (t.value === 'debugger') {
        this.next();
        this.eatPunct(';');
        return;
      }
    }

    this.parseExpr();
    this.eatPunct(';');
  }

  parseExpr(inForHeader = false) {
    while (!this.eof()) {
      this.parseAssignmentExpr(inForHeader);
      if (!this.eatPunct(',')) break;
    }
  }

  parseAssignmentExpr(inForHeader = false, inferredName = '') {
    if (this.eof()) return;
    if (this.isArrowAtCurrent()) {
      this.parseArrowFunction();
      return;
    }
    this.parseConditionalExpr(inForHeader, inferredName);
    const t = this.peek();
    if (
      t && t.type === 'punct' &&
      (t.value === '=' || t.value === '+=' || t.value === '-=' || t.value === '*=' ||
       t.value === '/=' || t.value === '%=' || t.value === '**=' || t.value === '<<=' ||
       t.value === '>>=' || t.value === '>>>=' || t.value === '&=' || t.value === '^=' ||
       t.value === '|=' || t.value === '&&=' || t.value === '||=' || t.value === '??=')
    ) {
      this.next();
      this.parseAssignmentExpr(inForHeader);
    }
  }

  parseConditionalExpr(inForHeader = false, inferredName = '') {
    this.parseBinaryExpr(inForHeader, inferredName);
    if (this.eatPunct('?')) {
      this.parseAssignmentExpr(false);
      this.eatPunct(':');
      this.parseAssignmentExpr(inForHeader);
    }
  }

  parseBinaryExpr(inForHeader = false, inferredName = '') {
    this.parseUnaryExpr(inForHeader, inferredName);
    while (!this.eof()) {
      const t = this.peek();
      if (!t) break;
      if (t.type === 'id') {
        if (t.value === 'instanceof' || (t.value === 'in' && !inForHeader)) {
          this.next();
          this.parseUnaryExpr(inForHeader);
          continue;
        }
        break;
      }
      if (t.type === 'punct') {
        if (
          t.value === '||' || t.value === '&&' || t.value === '??' ||
          t.value === '|' || t.value === '^' || t.value === '&' ||
          t.value === '==' || t.value === '!=' || t.value === '===' || t.value === '!==' ||
          t.value === '<' || t.value === '<=' || t.value === '>' || t.value === '>=' ||
          t.value === '<<' || t.value === '>>' || t.value === '>>>' ||
          t.value === '+' || t.value === '-' || t.value === '*' || t.value === '/' ||
          t.value === '%' || t.value === '**'
        ) {
          this.next();
          this.parseUnaryExpr(inForHeader);
          continue;
        }
      }
      break;
    }
  }

  parseUnaryExpr(inForHeader = false, inferredName = '') {
    const t = this.peek();
    if (!t) return;
    if (t.type === 'punct' && (t.value === '!' || t.value === '~' || t.value === '+' || t.value === '-' || t.value === '++' || t.value === '--')) {
      this.next();
      this.parseUnaryExpr(inForHeader);
      return;
    }
    if (t.type === 'id' && (t.value === 'typeof' || t.value === 'void' || t.value === 'delete' || t.value === 'await' || t.value === 'yield')) {
      this.next();
      if (t.value === 'yield' && this.eatPunct('*')) {
        // yield*
      }
      if (!this.eof() && !this.isPunct(';') && !this.isPunct(',') && !this.isPunct(')') && !this.isPunct('}') && !this.isPunct(']')) {
        this.parseUnaryExpr(inForHeader);
      }
      return;
    }
    this.parseLeftHandSideExpr(inferredName);
    while (this.isPunct('++') || this.isPunct('--')) {
      this.next();
    }
  }

  parseLeftHandSideExpr(inferredName = '') {
    this.parsePrimaryExpr(inferredName);
    while (!this.eof()) {
      if (this.eatPunct('?.')) {
        if (this.eatPunct('(')) {
          this.parseArgList();
          this.eatPunct(')');
        } else if (this.eatPunct('[')) {
          this.parseExpr();
          this.eatPunct(']');
        } else if (this.peek()?.type === 'id') {
          // Optional property name is NOT a variable reference
          this.next();
        }
        continue;
      }
      if (this.eatPunct('.')) {
        // Property name after '.' is NOT a variable reference (even keywords)
        if (this.peek()?.type === 'id') {
          this.next();
        }
        continue;
      }
      if (this.eatPunct('[')) {
        this.parseExpr();
        this.eatPunct(']');
        continue;
      }
      if (this.eatPunct('(')) {
        this.parseArgList();
        this.eatPunct(')');
        continue;
      }
      // Tagged template literal: tag`...`
      const t = this.peek();
      if (t && (t.type === 'template_no_sub' || t.type === 'template_head')) {
        this.parseTemplateLiteral();
        continue;
      }
      break;
    }
  }

  parseArgList() {
    while (!this.eof() && !this.isPunct(')')) {
      this.eatPunct('...');
      this.parseAssignmentExpr();
      if (!this.eatPunct(',')) break;
    }
  }

  parseTemplateLiteral() {
    const t = this.next();
    if (!t || t.type === 'template_no_sub') return;
    while (!this.eof()) {
      this.parseExpr();
      const next = this.next();
      if (!next || next.type === 'template_tail') break;
    }
  }

  parseObjectLiteral() {
    this.eatPunct('{');
    while (!this.eof() && !this.isPunct('}')) {
      if (this.eatPunct('...')) {
        this.parseAssignmentExpr();
        if (!this.eatPunct(',')) break;
        continue;
      }

      // Check for async/get/set/* method modifiers (only when followed by key, not ':' or ',' or '}' or '(')
      let isMethodMod = false;
      const t0 = this.peek();
      const t1 = this.peek(1);
      if (t0 && t0.type === 'id' && (t0.value === 'async' || t0.value === 'get' || t0.value === 'set')) {
        if (t1 && !(t1.type === 'punct' && (t1.value === ':' || t1.value === ',' || t1.value === '}' || t1.value === '(' || t1.value === '='))) {
          isMethodMod = true;
          this.next();
        }
      }
      if (this.eatPunct('*')) isMethodMod = true;

      let keyName = '';
      if (this.eatPunct('[')) {
        this.parseAssignmentExpr();
        this.eatPunct(']');
      } else {
        const keyTok = this.next();
        if (!keyTok) break;
        if (keyTok.type === 'id') {
          keyName = keyTok.value;
          // Shorthand property: `{ foo }` or `{ foo = default }` -> `foo` IS a reference!
          const after = this.peek();
          if (!isMethodMod && after && (after.type === 'punct' && (after.value === ',' || after.value === '}' || after.value === '='))) {
            this.recordRef(keyTok);
            if (this.eatPunct('=')) {
              this.parseAssignmentExpr();
            }
            if (!this.eatPunct(',')) break;
            continue;
          }
        }
      }

      if (this.eatPunct('(')) {
        this.pushScope('function', `${this.scope.enclosingFunctionName()}.${keyName || '<method>'}`);
        this.parseParamList();
        this.eatPunct(')');
        if (this.isPunct('{')) this.parseBlock(false);
        this.popScope();
      } else if (this.eatPunct(':')) {
        this.parseAssignmentExpr(false, keyName);
      }

      if (!this.eatPunct(',')) break;
    }
    this.eatPunct('}');
  }

  parseArrayLiteral() {
    this.eatPunct('[');
    while (!this.eof() && !this.isPunct(']')) {
      if (this.eatPunct(',')) continue;
      this.eatPunct('...');
      this.parseAssignmentExpr();
      if (!this.eatPunct(',')) break;
    }
    this.eatPunct(']');
  }

  parsePrimaryExpr(inferredName = '') {
    if (this.eof()) return;
    if (this.isArrowAtCurrent()) {
      this.parseArrowFunction();
      return;
    }
    const t = this.peek();

    if (t.type === 'id') {
      if (t.value === 'function' || (t.value === 'async' && this.isId('function', 1) && !this.peek(1)?.nlBefore)) {
        this.parseFunction(false, inferredName);
        return;
      }
      if (t.value === 'class') {
        this.parseClass(false);
        return;
      }
      if (t.value === 'new') {
        this.next();
        if (this.eatPunct('.')) {
          this.next(); // new.target
          return;
        }
        this.parseLeftHandSideExpr();
        return;
      }
      this.next();
      if (!KEYWORDS.has(t.value)) {
        this.recordRef(t);
      }
      return;
    }

    if (t.type === 'string' || t.type === 'number' || t.type === 'regex') {
      this.next();
      return;
    }

    if (t.type === 'template_no_sub' || t.type === 'template_head') {
      this.parseTemplateLiteral();
      return;
    }

    if (this.eatPunct('(')) {
      this.parseExpr();
      this.eatPunct(')');
      return;
    }

    if (this.isPunct('{')) {
      this.parseObjectLiteral();
      return;
    }

    if (this.isPunct('[')) {
      this.parseArrayLiteral();
      return;
    }

    // Consume unexpected token safely to guarantee forward progress
    this.next();
  }
}

function parseCli(argv) {
  let jsonOut = false;
  const allow = new Set();
  const files = [];
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--json') {
      jsonOut = true;
    } else if (a === '--allow' && i + 1 < argv.length) {
      for (const item of argv[++i].split(',')) {
        const s = item.trim();
        if (s) allow.add(s);
      }
    } else if (a.startsWith('--allow=')) {
      for (const item of a.slice('--allow='.length).split(',')) {
        const s = item.trim();
        if (s) allow.add(s);
      }
    } else if (a === '--help' || a === '-h') {
      console.log('Usage: node scripts/check_web_undef.mjs [--json] [--allow a,b] [file.html | file.js | -]');
      process.exit(0);
    } else {
      files.push(a);
    }
  }
  if (files.length === 0) files.push('web/team.html');
  return { jsonOut, allow, files };
}

async function readStdin() {
  const chunks = [];
  for await (const chunk of process.stdin) {
    chunks.push(chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

async function main() {
  const { jsonOut, allow, files } = parseCli(process.argv.slice(2));
  const allFindings = [];
  let checkedScripts = 0;

  for (const file of files) {
    let content;
    let displayName;
    if (file === '-') {
      content = await readStdin();
      displayName = '<stdin>';
    } else {
      const resolved = path.resolve(file);
      content = fs.readFileSync(resolved, 'utf8');
      displayName = file;
    }
    const scripts = extractScripts(content, displayName);
    for (const s of scripts) {
      checkedScripts += 1;
      const tokens = tokenize(s.code, s.lineOffset);
      const analyzer = new Analyzer(tokens, s.label, allow);
      allFindings.push(...analyzer.analyze());
    }
  }

  if (jsonOut) {
    console.log(JSON.stringify({ ok: allFindings.length === 0, checkedScripts, findings: allFindings }, null, 2));
  } else if (allFindings.length === 0) {
    console.log(`check_web_undef: OK (${checkedScripts} script block(s) checked, 0 undeclared identifiers)`);
  } else {
    console.error(`check_web_undef: FAIL (${allFindings.length} undeclared identifier reference(s) found)`);
    for (const f of allFindings) {
      console.error(`  ${f.label}:${f.line}:${f.col}  undeclared '${f.name}' (in ${f.inFunction})`);
    }
  }
  process.exit(allFindings.length === 0 ? 0 : 1);
}

main();
