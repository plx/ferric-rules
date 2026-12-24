; Slots are walked in the order of the pattern, and a slot with several splits
; tries each one before the walk goes on to the next slot.
(deftemplate t (slot a) (multislot m) (slot c))
(deffunction say (?tag ?x) (printout t ?tag " " ?x crlf) (neq ?x no))
(defrule forward
  (t (a ?a&:(say a ?a)) (m $?x ?y&:(say m ?y) $?z) (c ?c&:(say c ?c)))
  => (printout t "forward " ?x ?y ?z crlf))
(defrule backward
  (t (c ?c&:(say last ?c)) (m $? ?y&:(say item ?y)) (a ?a&:(say first ?a)))
  => (printout t "backward " ?y crlf))
(deffacts d (t (a 1) (m x no y) (c 2)) (t (a no) (m x) (c 3)) (t (a 4) (m) (c no)))
(defrule z (declare (salience -10)) => (printout t "done" crlf))
