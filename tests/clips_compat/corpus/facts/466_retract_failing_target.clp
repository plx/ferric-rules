; A target whose evaluation fails is reported, and the remaining targets are
; still retracted before the rule stops; a later deffunction target is not
; called. The run ends there, so the join tests count the retracted facts:
; each draws a name when its negated pattern loses its fact, and the next run
; prints the name that follows.
(deffacts d (key 1) (sym zz))
(deffunction bad (?x) (+ 5 ?x) 77)
(deffunction pick (?f) (printout t "unexpected call" crlf) ?f)
(defrule start (declare (salience 20)) =>
  (printout t "next name " (gensym*) crlf)
  (assert (a) (b) (c)) (assert (go)))
(defrule no-a (key ?n) (not (a)) (go) (key ?m&:(neq ?n (gensym*))) => (printout t "unreached a" crlf))
(defrule no-b (key ?n) (not (b)) (go) (key ?m&:(neq ?n (gensym*))) => (printout t "unreached b" crlf))
(defrule no-c (key ?n) (not (c)) (go) (key ?m&:(neq ?n (gensym*))) => (printout t "unreached c" crlf))
(defrule run (declare (salience 10)) ?e <- (a) ?f <- (b) ?g <- (c) (sym ?x) (go) =>
  (printout t "start" crlf)
  (retract (bad ?x) ?f (pick ?g) ?e)
  (printout t "unreached" crlf))
