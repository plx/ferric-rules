; The logical name of a rule's `printout` may be any expression.
(defglobal ?*out* = t ?*quiet* = nil)
(deffacts d (channel t))
(deffunction emit (?r $?x) (printout ?r (implode$ ?x) crlf))
(defrule function-parameter (declare (salience 5)) => (emit t hello "two words"))
(defrule global-variable (declare (salience 4)) => (printout ?*out* "global channel" crlf))
(defrule pattern-variable (declare (salience 3)) (channel ?c) => (printout ?c "matched channel" crlf))
(defrule bound-variable (declare (salience 2)) =>
  (bind ?r "t")
  (if (stringp ?r) then (printout ?r "bound channel" crlf)))
(defrule call (declare (salience 1)) => (printout (sym-cat t) "call channel" crlf))
(defrule quiet => (printout ?*quiet* "unprinted" (emit t "not evaluated") crlf) (printout t "done" crlf))
