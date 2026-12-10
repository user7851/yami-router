from __future__ import annotations

import ast
import operator
from typing import Any

from modular_agent.contracts.protocol import ToolSpec


class CalculatorModule:
    name = "calculator"

    def __init__(self) -> None:
        self.status = "available"
        self._operators = {ast.Add: operator.add, ast.Sub: operator.sub, ast.Mult: operator.mul, ast.Div: operator.truediv, ast.Pow: operator.pow, ast.USub: operator.neg, ast.UAdd: operator.pos, ast.Mod: operator.mod}

    def tools(self) -> list[ToolSpec]:
        if self.status != "available":
            return []
        return [ToolSpec("calculator.evaluate", "Evaluate a basic arithmetic expression.", {"type": "object", "properties": {"expression": {"type": "string"}}, "required": ["expression"], "additionalProperties": False})]

    def execute(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        if self.status != "available" or name != "calculator.evaluate":
            raise ValueError(f"Tool {name!r} is not available")
        return {"result": self._eval(arguments["expression"])}

    def _eval(self, expression: str) -> int | float:
        if len(expression) > 200:
            raise ValueError("Expression is too long")
        tree = ast.parse(expression, mode="eval")
        def visit(node: ast.AST) -> int | float:
            if isinstance(node, ast.Expression):
                return visit(node.body)
            if isinstance(node, ast.Constant) and type(node.value) in (int, float):
                return node.value
            if isinstance(node, ast.BinOp) and type(node.op) in self._operators:
                left, right = visit(node.left), visit(node.right)
                if isinstance(node.op, ast.Pow) and abs(right) > 10:
                    raise ValueError("Exponent is too large")
                result = self._operators[type(node.op)](left, right)
                if abs(result) > 1e100:
                    raise ValueError("Result is too large")
                return result
            if isinstance(node, ast.UnaryOp) and type(node.op) in self._operators:
                return self._operators[type(node.op)](visit(node.operand))
            raise ValueError("Only basic arithmetic is allowed")
        return visit(tree)
