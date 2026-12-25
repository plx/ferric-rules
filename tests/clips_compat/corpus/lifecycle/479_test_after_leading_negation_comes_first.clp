; For a rule that starts with a negation and is added over facts, CLIPS evaluates the test
; CE before it looks for a fact that blocks the rule, and while it is FALSE none does.
; Later the test runs for every match of the negated condition, whether or not there is one
; already.
(defglobal ?*level* = 0)
(deffunction above (?level ?name) (printout t "  test " ?name crlf) (> ?*level* ?level))
(defrule old (item ?x) => (printout t "old " ?x crlf))
(deffacts d (item 1) (item 2))
