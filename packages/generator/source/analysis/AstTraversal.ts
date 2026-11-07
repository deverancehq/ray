import type { Block, Expression, Statement, TypeNode } from '@ray/parser';

export interface AstVisitor {
  readonly onStatement?: (statement: Statement) => void;
  readonly onExpression?: (expression: Expression) => void;
  readonly onFunction?: (body: Block) => void;
}

const visitType = (node: TypeNode, visitor: AstVisitor): void => {
  switch (node.kind) {
    case 'ArrayType':
      visitType(node.element, visitor);
      return;
    case 'TableType':
      node.fields.forEach((field) => visitType(field.type, visitor));
      return;
    case 'FunctionType':
      node.parameters.forEach((parameter) =>
        visitType(parameter.type, visitor)
      );
      visitType(node.returnType, visitor);
      return;
    case 'UnionType':
      node.members.forEach((member) => visitType(member, visitor));
      return;
    case 'OptionalType':
      visitType(node.inner, visitor);
      return;
    case 'NamedType':
    case 'LiteralType':
      return;
  }
};

export const traverseBlock = (
  block: Block,
  visitor: AstVisitor,
  descendIntoFunctions: boolean
): void => {
  block.statements.forEach((statement) =>
    traverseStatement(statement, visitor, descendIntoFunctions)
  );
};

export const traverseStatement = (
  statement: Statement,
  visitor: AstVisitor,
  descendIntoFunctions: boolean
): void => {
  visitor.onStatement?.(statement);

  switch (statement.kind) {
    case 'LocalStatement':
    case 'ConstStatement':
      if (statement.typeAnnotation !== null) {
        visitType(statement.typeAnnotation, visitor);
      }

      if (statement.initializer !== null) {
        traverseExpression(
          statement.initializer,
          visitor,
          descendIntoFunctions
        );
      }

      return;
    case 'AssignmentStatement':
      traverseExpression(statement.target, visitor, descendIntoFunctions);
      traverseExpression(statement.value, visitor, descendIntoFunctions);
      return;
    case 'ExpressionStatement':
      traverseExpression(statement.expression, visitor, descendIntoFunctions);
      return;
    case 'IfStatement':
      statement.clauses.forEach((clause) => {
        traverseExpression(clause.condition, visitor, descendIntoFunctions);
        traverseBlock(clause.body, visitor, descendIntoFunctions);
      });

      if (statement.elseBody !== null) {
        traverseBlock(statement.elseBody, visitor, descendIntoFunctions);
      }

      return;
    case 'WhileStatement':
      traverseExpression(statement.condition, visitor, descendIntoFunctions);
      traverseBlock(statement.body, visitor, descendIntoFunctions);
      return;
    case 'RepeatStatement':
      traverseBlock(statement.body, visitor, descendIntoFunctions);
      traverseExpression(statement.condition, visitor, descendIntoFunctions);
      return;
    case 'NumericForStatement':
      if (statement.typeAnnotation !== null) {
        visitType(statement.typeAnnotation, visitor);
      }

      traverseExpression(statement.start, visitor, descendIntoFunctions);
      traverseExpression(statement.end, visitor, descendIntoFunctions);

      if (statement.step !== null) {
        traverseExpression(statement.step, visitor, descendIntoFunctions);
      }

      traverseBlock(statement.body, visitor, descendIntoFunctions);
      return;
    case 'DoStatement':
      traverseBlock(statement.body, visitor, descendIntoFunctions);
      return;
    case 'FunctionDeclaration':
      statement.parameters.forEach((parameter) => {
        if (parameter.typeAnnotation !== null) {
          visitType(parameter.typeAnnotation, visitor);
        }
      });

      if (statement.returnType !== null) {
        visitType(statement.returnType, visitor);
      }

      if (descendIntoFunctions) {
        visitor.onFunction?.(statement.body);
        traverseBlock(statement.body, visitor, true);
      }

      return;
    case 'ReturnStatement':
      if (statement.value !== null) {
        traverseExpression(statement.value, visitor, descendIntoFunctions);
      }

      return;
    case 'TypeAliasStatement':
      visitType(statement.type, visitor);
      return;
    case 'BreakStatement':
    case 'ContinueStatement':
      return;
  }
};

export const traverseExpression = (
  expression: Expression,
  visitor: AstVisitor,
  descendIntoFunctions: boolean
): void => {
  visitor.onExpression?.(expression);

  switch (expression.kind) {
    case 'BinaryExpression':
      traverseExpression(expression.left, visitor, descendIntoFunctions);
      traverseExpression(expression.right, visitor, descendIntoFunctions);
      return;
    case 'UnaryExpression':
      traverseExpression(expression.operand, visitor, descendIntoFunctions);
      return;
    case 'CallExpression':
      traverseExpression(expression.callee, visitor, descendIntoFunctions);
      expression.argumentsList.forEach((argument) =>
        traverseExpression(argument, visitor, descendIntoFunctions)
      );
      return;
    case 'MemberExpression':
      traverseExpression(expression.target, visitor, descendIntoFunctions);
      return;
    case 'IndexExpression':
      traverseExpression(expression.target, visitor, descendIntoFunctions);
      traverseExpression(expression.index, visitor, descendIntoFunctions);
      return;
    case 'InterpolatedStringExpression':
      expression.parts.forEach((part) => {
        if (typeof part !== 'string') {
          traverseExpression(part, visitor, descendIntoFunctions);
        }
      });
      return;
    case 'TableExpression':
      expression.fields.forEach((field) =>
        traverseExpression(field.value, visitor, descendIntoFunctions)
      );
      return;
    case 'ArrayExpression':
      expression.elements.forEach((element) =>
        traverseExpression(element, visitor, descendIntoFunctions)
      );
      return;
    case 'ParenthesizedExpression':
      traverseExpression(expression.inner, visitor, descendIntoFunctions);
      return;
    case 'IfExpression':
      traverseExpression(expression.condition, visitor, descendIntoFunctions);
      traverseExpression(
        expression.thenExpression,
        visitor,
        descendIntoFunctions
      );
      traverseExpression(
        expression.elseExpression,
        visitor,
        descendIntoFunctions
      );
      return;
    case 'FunctionExpression':
      expression.parameters.forEach((parameter) => {
        if (parameter.typeAnnotation !== null) {
          visitType(parameter.typeAnnotation, visitor);
        }
      });

      if (expression.returnType !== null) {
        visitType(expression.returnType, visitor);
      }

      if (descendIntoFunctions) {
        visitor.onFunction?.(expression.body);
        traverseBlock(expression.body, visitor, true);
      }

      return;
    case 'NumberLiteral':
    case 'StringLiteral':
    case 'BooleanLiteral':
    case 'NullLiteral':
    case 'IdentifierExpression':
      return;
  }
};

export const collectBoundNames = (block: Block): Set<string> => {
  const names = new Set<string>();

  traverseBlock(
    block,
    {
      onStatement: (statement) => {
        if (
          statement.kind === 'LocalStatement' ||
          statement.kind === 'ConstStatement' ||
          statement.kind === 'NumericForStatement' ||
          statement.kind === 'FunctionDeclaration'
        ) {
          names.add(statement.name);
        }
      },
    },
    false
  );

  return names;
};

export const collectNamesReferencedInNestedFunctions = (
  block: Block
): Set<string> => {
  const names = new Set<string>();

  traverseBlock(
    block,
    {
      onFunction: (body) => {
        traverseBlock(
          body,
          {
            onExpression: (expression) => {
              if (expression.kind === 'IdentifierExpression') {
                names.add(expression.name);
              }
            },
          },
          true
        );
      },
    },
    true
  );

  return names;
};

export const collectFreeNames = (block: Block): string[] => {
  const bound = collectBoundNames(block);
  const referenced = new Set<string>();

  traverseBlock(
    block,
    {
      onExpression: (expression) => {
        if (expression.kind === 'IdentifierExpression') {
          referenced.add(expression.name);
        }
      },
    },
    true
  );

  return [...referenced].filter((name) => !bound.has(name));
};
