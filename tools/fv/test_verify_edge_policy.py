import unittest
from verify_edge_policy import SOURCE, verify


class PolicyTests(unittest.TestCase):
    def setUp(self):
        self.src = SOURCE.read_text(encoding="utf-8")

    def test_partition(self):
        self.assertEqual(len(verify(self.src)), 64)

    def test_counterexamples(self):
        for before, after in [
            ("required && !cjs", "required && cjs"),
            ("required && runtime", "required && runtime && !builtin"),
            ('if (builtin) return "builtin"', 'if (builtin) return "runtime"'),
            ('if (dynamicNode) return "unknown-builtin"', 'if (dynamicNode) return "checker"'),
            ('if (checker) return "checker"', 'if (checker) return "unresolved"'),
        ]:
            with self.subTest(after=after), self.assertRaisesRegex(ValueError, "expected .*got"):
                verify(self.src.replace(before, after))

    def test_reject_outside_grammar(self):
        for change in [
            self.src + "edgeSource();\n",
            self.src.replace("required: boolean", "required: any"),
            self.src.replace("if (builtin)", "if (runtime || builtin)"),
            self.src.replace("if (builtin)", "if (typo)"),
            self.src.replace('return "skip"', 'return\n"skip"'),
            self.src.replace("if (builtin)", 'if (builtin) return "builtin";\n  if (builtin)'),
            self.src.replace('  return "unresolved";\n}', '}'),
        ]:
            with self.subTest(src=change), self.assertRaises(ValueError):
                verify(change)


if __name__ == "__main__":
    unittest.main()
