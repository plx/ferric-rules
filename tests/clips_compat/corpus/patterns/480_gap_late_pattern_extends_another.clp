; The new pattern goes on where the old one ends. CLIPS sends the facts through the
; end of the old one again.
(deftemplate t (slot a) (slot b))
(defrule start (declare (salience 10)) (go) =>
  (build "(defrule n1 (t (a 1) (b ?y&~3)) => (printout t \"n1 \" ?y crlf))")
  (build "(defrule n2 (go) (t (a 1)) => (printout t \"n2\" crlf))"))
(defrule old (t (a 1)) => (printout t "old" crlf))
(deffacts f (go) (t (a 1) (b 2)))
