const test = require("node:test");
const assert = require("node:assert");
const path = require("node:path");
const { isWithin, projectRoots } = require("../out/project.js");

const at = (...parts) => path.join(path.sep, ...parts);

test("the members of a workspace are not projects of their own", () => {
  const shop = at("repo", "shop");
  const dirs = [at("repo", "shop", "iam"), shop, at("repo", "shop", "web", "app"), at("repo", "shop-old"), at("repo", "blog")];
  assert.deepStrictEqual(projectRoots(dirs), [at("repo", "blog"), shop, at("repo", "shop-old")]);
  assert.deepStrictEqual(projectRoots([]), []);
});

test("a directory is within itself and its parents, and not within a sibling", () => {
  assert.ok(isWithin(at("a", "b"), at("a", "b")));
  assert.ok(isWithin(at("a", "..b"), at("a")));
  assert.ok(!isWithin(at("a"), at("a", "b")));
  assert.ok(!isWithin(at("ab"), at("a")));
});
