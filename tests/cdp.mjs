export async function targets(port) {
  const response = await fetch(`http://127.0.0.1:${port}/json`);
  return (await response.json()).filter((target) => target.type === "page");
}

export class Cdp {
  static async connect(wsUrl) {
    const cdp = new Cdp();
    cdp.ws = new WebSocket(wsUrl);
    cdp.nextId = 1;
    cdp.pending = new Map();
    cdp.ws.onmessage = (event) => {
      const message = JSON.parse(event.data);
      const pending = cdp.pending.get(message.id);
      if (pending) {
        cdp.pending.delete(message.id);
        message.error ? pending.reject(new Error(message.error.message)) : pending.resolve(message.result);
      }
    };
    cdp.ws.onclose = () => {
      for (const pending of cdp.pending.values()) pending.reject(new Error("CDP disconnected"));
      cdp.pending.clear();
    };
    await new Promise((resolve, reject) => {
      cdp.ws.onopen = resolve;
      cdp.ws.onerror = reject;
    });
    return cdp;
  }
  send(method, params = {}) {
    const id = this.nextId++;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  async eval(expression, userGesture = false) {
    const result = await this.send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture });
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
    return result.result.value;
  }
  close() {
    this.ws.close();
  }
}
