;; Expressions may spell a variable either way; fields of other scopes too.
(deffacts d (a 1 2) (b 1) (c 3))
(defrule call (a $?x) (test (eq (length$ ?x) 2)) (b ?y&:(member$ ?y ?x)) => (printout t "call " ?y crlf))
(defrule single (b ?y) (test (eq $?y 1)) => (printout t "single " ?y crlf))
(defrule scope (declare (salience -1)) (not (a ?z)) (c $?z) => (printout t "scope " ?z crlf))
