"""Single changes to files made of lists in round brackets, each kind of list and each of its words in turn."""
import re


def lists(s, end=None):
    """Where each list starts and ends, with its name and the places of its own words.

    >>> lists('(A 1 "x y"(B 2))')
    [(0, 16, 'A', [(3, 4), (5, 10)]), (10, 15, 'B', [(13, 14)])]
    """
    out, open_, limit = [], [], len(s) if end is None else end
    for m in re.finditer(r'"(?:[^"\\\n]|\\.)*"|[()]|[^\s()"]+', s):
        if m.start() >= limit: break
        w = m.group()
        if w == '(': open_.append([m.start(), None, None, []]); out.append(open_[-1])
        elif w == ')':
            if open_: open_.pop()[1] = m.end()
        elif open_:
            if open_[-1][2] is None: open_[-1][2] = w
            else: open_[-1][3].append(m.span())
    return [tuple(x) for x in out if x[1] and x[2]]


def changes(bases, skip=(), each=1):
    """(name, text) of every change, made in the shortest of `bases` that has the list; `each` is how many lists of a name are tried.

    >>> [n for n, _ in changes({'b': '(A 1(B x))'})]
    ['A-0-none', 'A-0-twice', 'A-0-bare', 'A-0-0-gone', 'A-0-0-0', 'A-0-0--1', 'A-0-0-7', 'A-0-0-300000000', 'A-0-0-ZZ', 'B-0-none', 'B-0-twice', 'B-0-bare', 'B-0-0-gone', 'B-0-0-ZZ']
    """
    first = {}
    for k in sorted(bases, key=lambda k: (len(bases[k]), k)):
        for x in lists(bases[k]):
            held = first.setdefault(x[2], (k, []))
            # What stands in another kind of list is another case.
            if held[0] == k and len(held[1]) < each and x[2] not in skip: held[1].append(x)
    for name in sorted(first):
        k, all_ = first[name]; s = bases[k]
        for i, (a, b, _, words) in enumerate(all_):
            t = f'{name}-{i}-'
            yield t + 'none', s[:a] + s[b:]
            yield t + 'twice', s[:b] + s[a:b] + s[b:]
            yield t + 'bare', s[:a] + '(' + ' '.join([name] + [s[p:q] for p, q in words]) + ')' + s[b:]
            for j, (p, q) in enumerate(words[:10]):
                yield f'{t}{j}-gone', s[:p] + s[q:]
                for w in (['0', '-1', '1', '7', '300000000', 'ZZ'] if re.fullmatch(r'-?\d+', s[p:q]) else ['ZZ']):
                    if w != s[p:q]: yield f'{t}{j}-{w}', s[:p] + ('"ZZ"' if s[p] == '"' else w) + s[q:]


if __name__ == '__main__':
    import doctest, sys
    sys.exit(doctest.testmod()[0] > 0)
