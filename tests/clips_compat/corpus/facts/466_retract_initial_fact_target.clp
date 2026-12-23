; A target that names the initial fact does not keep the later ones: their facts
; are retracted, and a deffunction among them is called until a wrong-type
; target fails. The rule then stops, so the join tests count the retracted
; facts: each draws a name when its negated pattern loses its fact, and the next
; run prints the name that follows.
(deffacts d (key 1))
(deffunction pick (?f) (printout t "pick " (fact-relation ?f) crlf) ?f)
(defrule start (declare (salience 20)) =>
  (printout t "next name " (gensym*) crlf)
  (assert (a) (b) (c) (d)) (assert (go)))
(defrule no-a (key ?n) (not (a)) (go) (key ?m&:(neq ?n (gensym*))) => (printout t "unreached a" crlf))
(defrule no-b (key ?n) (not (b)) (go) (key ?m&:(neq ?n (gensym*))) => (printout t "unreached b" crlf))
(defrule no-c (key ?n) (not (c)) (go) (key ?m&:(neq ?n (gensym*))) => (printout t "unreached c" crlf))
(defrule no-d (key ?n) (not (d)) (go) (key ?m&:(neq ?n (gensym*))) => (printout t "unreached d" crlf))
(defrule run (declare (salience 10)) ?e <- (a) ?f <- (b) ?g <- (c) ?h <- (d) (go) =>
  (printout t "start" crlf)
  (retract 0 (pick ?e) no-fact ?f (pick ?g) ?h)
  (printout t "unreached" crlf))
