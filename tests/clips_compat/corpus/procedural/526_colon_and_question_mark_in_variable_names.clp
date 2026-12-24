; A name starts with a letter, and then takes any character that a symbol does.
(deftemplate point (slot x) (slot y:z))

(deffunction loops (?p:1 $?q:n)
  (bind ?sum? 0)
  (loop-for-count (?i:n 1 3) (bind ?sum? (+ ?sum? ?i:n)))
  (progn$ (?e:f ?q:n) (printout t ?e:f ?e:f-index " "))
  (foreach ?g,h ?q:n (printout t ?g,h-index ?g,h " "))
  (printout t ?sum? ?p:1 crlf))

(defmethod shape ((?m:n INTEGER) ($?rest:s SYMBOL))
  (create$ ?m:n ?rest:s))

(deffacts seed
  (numbers 1 2 3 4)
  (point (x 5) (y:z 6)))

(defrule names
  ?f:x <- (numbers ?x:01 ?x:1.5 ?x:?y ?x?)
  =>
  (printout t ?x:01 ?x:1.5 ?x:?y ?x? crlf)
  (retract ?f:x)
  (loops 9 a b)
  (printout t (shape 1 c d) crlf)
  (do-for-all-facts ((?p point)) TRUE
    (printout t ?p:x " " ?p:y:z crlf)))

(defrule gone
  (not (numbers $?))
  =>
  (printout t "gone" crlf))
