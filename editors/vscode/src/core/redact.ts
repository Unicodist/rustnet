// Keeps the values of environment variables, which are often secrets, out of
// the logs that people paste into bug reports.

const HIDDEN = "***";

/** The debug configuration as JSON, without the values in its `env`. */
export function describeConfiguration(config: Readonly<Record<string, unknown>>): string {
  const env = config.env;
  if (typeof env !== "object" || env === null) {
    return JSON.stringify(config);
  }
  return JSON.stringify({ ...config, env: Object.fromEntries(Object.keys(env).map((name) => [name, HIDDEN])) });
}

/** `docker run` arguments as one line, without the values they give to environment variables. */
export function describeRunArgs(args: readonly string[]): string {
  return args
    .map((arg, i) => {
      const separate = i > 0 && (args[i - 1] === "-e" || args[i - 1] === "--env");
      const match = (separate ? /^([^=]*=)/ : /^((?:--env=|-e)[^=]*=)/).exec(arg);
      return match === null ? arg : `${match[1]}${HIDDEN}`;
    })
    .join(" ");
}
